# API 參考

[English](api-reference.md) · [中文](api-reference.zh.md)

任何運行中的實例 **`/docs`** 路徑下都有實時、可瀏覽的參考文檔（utoipa 註解生成的 Scalar UI）。

這個頁面是手寫的端點摘要。Scalar UI 是權威 spec。

## 鑒權

每個 `/comp/*` 跟 `/bff/v1/*` 端點都需要 `Authorization: Bearer <Supabase JWT>`。用 token 的 `alg` 头选校验器：非对称签名（ES256/RS256/EdDSA）走项目的 JWKS 校验，地址取自 `SUPABASE_JWKS_URL`，或由 `SUPABASE_URL` 推导——自 Supabase 2025 年 JWT Signing Keys 上线后这是默认路径。尚未迁移的部署仍可用旧的 HS256 + 共享密钥 `SUPABASE_JWT_SECRET`；两个来源至少要配一个，否则服务器拒绝启动。`sub` claim 必須是個 UUID；該 UUID 即該請求的 user_id。

部署设置了 `CALLER_SECRET` 时，每个需要 bearer 鉴权的端点还要求 `x-caller-secret: <其中一个 secret>`。它在 bearer 之前检查：缺失或不对返回 `403`，带代码的响应体里是 `code: caller_forbidden`，不管有没有带 token。`/healthz`、`/docs` 和 `/svc/v1/*` 从不要求它。见[部署](deploying.zh.md)。

`/healthz` 跟 `/docs` 是公開的。`/svc/v1/*` 是第三類：以共享 secret header 放行，從不認 bearer token——見[服務端點](#服務端點)。

## 公開端點

### `GET /healthz`

存活探針。無需鑒權。

```bash
curl http://localhost:8080/healthz
```

```json
{
  "status": "ok",
  "service": "eros-engine",
  "version": "1.0.x",
  "timestamp": "2026-05-05T19:06:05.309302232+00:00"
}
```

## 對話生命周期

### `POST /comp/chat/start`

對指定人格基因開新 chat session。如果 `(genome_id, jwt_user_id)` 對應的 `persona_instance` 還不存在，服務器先建一個，然後建一個引用該 instance 的 `chat_session`。

```bash
curl -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -d '{"genome_id":"11d6a45a-1fd9-4fe6-a943-3f049035eb68"}' \
  http://localhost:8080/comp/chat/start
```

```json
{
  "session_id": "5f7e…",
  "instance_id": "…",
  "persona_name": "Aria",
  "is_new": true
}
```

`is_new=false` 表示同一用戶用同一個 `genome_id` 再調 `/start`——引擎恢復已有 session 而不是建重複的。

可选的 `channel` 字段：`"text"`（默认）或 `"voice"`。开新/恢复是按频道隔离的
——语音频道的 start 永远不会恢复一个文本 session，反之亦然。语音客户端必须先
在这里用 `"channel": "voice"` 拿到 session，才能去调语音轮次端点。

可选的 `force_new` 字段：为 `true` 时跳过恢复，总是创建一个全新 session
（`is_new: true`），即使这个用户 × instance × channel 组合本有可以恢复的
session。默认 `false`/缺省保持原本的恢复优先行为。语音通话推荐使用：每通
电话都用 `{"channel": "voice", "force_new": true}` 开始，让每通电话都拿到
自己的 session，而不是接着上一通的。`POST /comp/chat/start` 本身没有内置
速率限制，暴露 `force_new` 的部署可能需要在下游做请求级别的限流。

可选的 `instance_id` 字段：显式指定 `persona_instance` id。缺省时服务器为
所给 `genome_id` 挑选（或自动创建）该用户的 instance；仅当 `instance_id`
缺省时 `genome_id` 才是必填。
`instance_id` 可以指向一个自带角色的实例（见 [byoc.zh.md](byoc.zh.md)）：会话不需要卡片，
也不需要 caller secret 就能打开，`persona_name` 为 `null`，因为名字只在卡片里。
该字段在响应里始终存在；genome 实例上它是字符串。

可选的 `is_demo` 字段：把新建的 session 标记为 demo。持久化到 session 的
`metadata.is_demo`，好感度管线读它来把正向评分乘以 `AFFINITY_DEMO_BOOST`
（默认 `1.4`），让好感度表在 demo 的轮次预算内有可见的移动。恢复已有
session 时忽略。

### `POST /comp/chat/{session_id}/message/stream`

流式聊天，返回 `text/event-stream`，使用 `meta → delta* → done → final`
状态机（详见 [SSE streaming chat 0.2 设计文档](superpowers/specs/2026-05-19-sse-streaming-chat-0.2-design.md)）。

请求体必须包含 `client_msg_id`（26..36 个 ASCII 可打印字符，任意 UUID 或
ULID）。同一对 `(session_id, client_msg_id)` 的重复请求将从
数据库重放历史帧，不会再次调用 OpenRouter；这个键永不过期。

```bash
curl -N -X POST \
  -H "Authorization: Bearer $JWT" \
  -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{"content":"hi","client_msg_id":"01J3333333333333333333333A"}' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

示例帧（每行 `data:` 后跟一个 JSON 对象）：

```text
data: {"type":"meta","message_id":"01J...","action_type":"reply","model":"x-ai/grok-4.20"}

data: {"type":"delta","message_id":"01J...","content":"你好"}

data: {"type":"done","message_id":"01J...","truncated":false,"usage":{"prompt_tokens":12,"completion_tokens":4,"total_tokens":16},"generation_id":"gen-abc"}

data: {"type":"final","filtered":false,"prompt_injected":null,"tier":null,"retries_chat":0,"retries_filter":0}
```

生成与连接是解耦的：客户端中途断线，回复仍会完整生成并落入历史（从历史接口或 Supabase Realtime 取），断线后失败的轮次通常会留下一条 `system_error`（例外见下文**失败轮次在历史里的样子**）。stream 轮次与异步端点共用同一张队列表（单次尝试，不做后台重试）。

帧字段说明：

- **`meta`** —— `message_id`、`action_type`、`model`（回答的那一跳在配置里的 id，或它的显示名；可能省略），`continues_from`（可选，本轮续接重试链时为上一条消息 id），以及 `image_withheld`（这一轮判了发图而请求没有 `image` 块时为 `true`，否则省略，见[没有交付的图](#a-withheld-picture)）。`action_type` 是以下之一：`reply` | `ghost` | `reply_image` | `reply_text_image` | `product_qa`（纯文本回复报告为 `reply`，不是 `reply_text`——线上协议里没有 `reply_text`）。`product_qa` 标记 v3.4 之前的出戏产品问答，只在重放那样一轮时出现；它被排除在伴侣上下文/记忆之外。客户端必须容忍未知的 `action_type` 值（新值可能在不打大版本号的情况下新增）。
- **`done`** —— `truncated`、`usage`（经 `OPENROUTER_USAGE_HIDDEN_KEYS` 过滤后；总是存在——不适用时为 `null`）、`generation_id`（OpenRouter id；总是存在——不适用时为 `null`），以及 `ghost_fallback`（bool；为 `false` 时整个字段省略）。`ghost_fallback: true` 标记一条最终解析为空、以静默回退形式交付的回复——它**不是** `action_type=ghost` 轮次，也不会动 ghost 计数。原因记录在落库行的 `metadata.fallback_reason` 上。承诺出图的轮次（`action_type=reply_text_image`）例外：文本半边为空是一条纯图片回复而不是沉默，因此它上报 `ghost_fallback: false`、不带 `fallback_reason`，尾随的 `image_request` 照常发出。
- **`final`** —— 本轮汇总：`filtered`（bool，回复是否被输出过滤）、`prompt_injected`（本轮注入的 trait tag 数组，无则为 `null`）、`tier`（回显请求的 `tier`，未传为 `null`）、`retries_chat`（命中的对话尝试下标，从 0 起）、`retries_filter`（实际服务的过滤模型尝试下标），以及自 v1.4.0 起的 `llm_attempts` / `gateway_errors`（**为空时整个字段省略**，见下）。
- **`speaker_session_id`**（`meta` 上，仅群聊轮次）—— 说这条消息的成员 session；1:1 轮次省略，所以 1:1 的帧不变。
- **`cast`**、**`speaker_error`** —— 仅群聊轮次，见 [group-chat.zh.md](group-chat.zh.md#一轮)。1:1 流不会发这两种帧。
- **`reasoning`** —— `content`：判官推理文本的一段（`{"type":"reasoning","content":"…"}`）。零条或多条，最先发出，排在 `action_response`、`body_state` 和第一个 `meta` 之前。只在问了判官的回合、并且它的模型返回了推理时才出现。判官只被问两种事：规则和掷骰都没有定下的动作，以及可以带图的普通回合要不要附图。body 规则可以打开推理，`reasoning = { enabled = false }` 或 `{ exclude = true }` 可以关闭（见 [model-config.zh.md](model-config.zh.md)）。判官没有返回推理时，1:1 的帧序列不变。内容仅供展示，不决定任何事；完整显示、折叠还是做成“思考中”提示，由客户端自行决定。判官回退到别的模型时，那个模型的推理接着往后追加，不发重置帧。群聊轮次的导演在 `cast` 之前发同样的帧。判官与导演的帧不带 `message_id`。
- **带 `message_id` 的 `reasoning`** —— 回复自己的推理：`{"type":"reasoning","message_id":"01K…","content":"…"}`，`message_id` 就是这条回复的，与它的 `meta`、`delta` 相同。聊天模型返回推理就会出现（由 body 规则控制，可按语气分开设，见 [model-config.zh.md](model-config.zh.md)）。一条回复的推理通常排在它第一个 `delta` 之前：在它的 `meta` 之后；如果这一轮的 output filter 要等生成结束才放出正文，则排在 `meta` 之前。供应商在正文之后才发的推理也照样转发。某次尝试失败、链路回退时，下一次尝试的帧带下一次尝试的 `message_id`；在 `meta` 之前就失败的尝试，会留下没有其他帧提到的 id 下的推理，所以客户端在收到 `final` 时丢掉还挂着的推理。仅供展示，不落库，重放时不重发。
- **`action_response`** —— 只在带 `action` 的回合出现：`user_message_id` 和 `response`（`"accept"` | `"refuse"`）。在第一个 `meta` 之前发一次，幂等重放时会重发（`reasoning` 帧不落库，重放时不重发）。客户端必须容忍不认识的帧类型。之后若该回合以 `error` 结束，这一轮就没有生效，历史里也不带它的 `response`。
- **`sources`** —— `message_id` 和 `sources`：为这条消息查到的网页，每项 `{title, url}`。只在带 [`web_search`](#web-search) 发送、而且回复确实查了的回合出现。只发一次，紧接在那条消息的 `done` 之前；幂等重放时会再发。
- **`body_state`** —— 这一回合回复写成时角色的状态：`user_message_id`；`effects`，仍在起作用的被接受的 give，新的在前，每项 `{item, name?, quantity, level, phase, step, steps}`（`level` 1–4，`phase` 为 `rising` | `peak` | `fading`，`steps` 中的第 `step` 步），没有时为 `[]`；`needs`，她的需求和情绪，共十个键，各为 `low` | `mid` | `high`：四项需求 `social`、`emotional`、`outing`、`indulgence` 静息在 `mid`（有嗜好的角色 `indulgence` 静息在 `high`），六种情绪 `anxiety`、`dejection`、`irritability`、`fear`、`elation`、`play` 静息在 `low`；她的状态未知时为 `null`（只有配了[判官 prompt](model-config.zh.md#她的需求和情绪) 的部署才保存这份状态，从她的第一个回合起就有，见 [life-events-needs.zh.md](life-events-needs.zh.md)）。有余效或她的状态已知时发，只发一次，在 `action_response`（若有）之后、第一个 `meta` 之前，幂等重放时重发（重放读的是已存的行，本条消息的标签一旦应用就在其中，所以档位可能与回复写成时的不同）。配了判官 prompt 的部署上，每个越过离线 ghost 和 goodwill ghost 的 1:1 回合都带它，不管这一轮有没有问判官，没有余效、各档都在静息位置时也带。她离线时被 ghost 的回合和因 goodwill 被 ghost 的回合不带。

**失败轮次在历史里的样子。** 以 `error` 结束的轮次没有生效：亲密度没有变化，动作轮次的用户行不带 `response`。通常还会留下一条 `system_error` 通知，它的 `user_message_id` 指向那条用户行。如果轮次失败之前已经有失败的回复尝试落库，就不留通知：回复链用尽时没有兜底话术可发（没有配置，或者整条链都是 BYOK，见 [byok.zh.md](byok.zh.md)），或者某一跳失败之后整轮超时。这时队列行按 `done` 结算，历史里保留每次失败尝试的 assistant 行，内容为空，或是它流出过的半截文本。async 端点的轮次走同一条管线，但最多可以尝试 `CHAT_QUEUE_MAX_ATTEMPTS` 次：还没有任何回复尝试落库就失败的会重试，只有最后一次尝试按上面的方式结算；已经有回复尝试落库之后才失败的不再重试。

**过滤轮次也是流式的。** 设为 `output_filter = "inline"` 的档就是普通的流式
轮次：回话模型软化自己的回复，没有东西被改写。当本轮的改写式 `output_filter` 生效时（见
[model-config.zh.md](model-config.zh.md)），改写结果会以普通的 `delta` 帧
陆续送到客户端，不是最后一次性给一整块——引擎会把过滤模型输出的前 120 个
字符先攒住做校验，通过之后再把后续内容边生成边推给客户端。如果某次尝试
已经吐出文本之后才失败，本轮会用一个新气泡顶替它，而不是接着写：

```text
data: {"type":"done","message_id":"01J...","truncated":true,"usage":null,"generation_id":null}

data: {"type":"meta","message_id":"01K...","action_type":"reply"}
```

——紧接着是下一次尝试自己的 `delta*` → `done`：可能是下一个过滤模型，也可能
在链路耗尽时是 fail-open 的原文。这里没有 `continues_from`——跟上面
重试链的情形不同，被顶替的半截文本从未落库，也就没有行可续。被顶替的气泡
本身在刷新历史时不会出现；只有最终生效的那条回复会留下来。只要客户端这一轮
收到过任何改写文本——哪怕后来被顶替、最终 fail-open 成了原文——`final.filtered`
都会是 `true`。

**`final.llm_attempts` / `final.gateway_errors` —— 非致命的失败通道。**
记录本轮所有失败的 LLM 尝试，覆盖七条「失败会改变你收到什么」的链：对话模型链、
输入过滤器、输出过滤器、PDE 判官、[场景主管](model-config.zh.md#taskspde_scene--场景主管opt-in)、图片 prompt 合成器、[服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)。一个都没有时两个字段
整个省略，所以干净的一轮与今天收到的逐字节一致。元素形状见
[llm-audit.zh.md](llm-audit.zh.md#失败的尝试llm_attempts--gateway_errors)——
这一帧序列化的就是审计列里那同一份结构。

```text
data: {"type":"final","filtered":false,"prompt_injected":null,"tier":null,"retries_chat":1,"retries_filter":0,"llm_attempts":[{"task":"chat_companion","model":"x-ai/grok-4.20","http_status":529,"provider_code":"529","message":"code=529: Overloaded"}]}
```

> **不要把它们渲染成错误。** 带着这两个字段的一轮完全可能是正常送达的——
> 上面这个例子就是主模型返回 `529`、fallback 接手答完的一轮，用户体验到的
> 是一条普通回复。它们存在的意义是让消费方能报警、能对账，而读者什么都看不到。

三种情形会带上它们：**恢复成功**的一轮（后续 hop 答了，回复真实且完整）；
**伪 ghost** 轮次（整条链都失败，引擎把一句罐头短语当正常回复送出，落库行的
`metadata.fallback_reason = "stream_failure"`——对终端用户来说这看起来就是一条
普通的短回复，这一帧是唯一的提示）；以及**乱码修复**轮次
（`metadata.fallback_reason = "garble_repaired"`，回复是从乱码 hop 里抢救出来的）。
`chat_vision` 与好感度评估的失败按设计永不上这一帧——两者都是 fail-open，
只落各自的审计表。**重放**的一轮发出的 `final` 两个列表都是空的，
跟它重新计算 `retries_chat` / `tier` / `prompt_injected` 而不是回读那一行是同一个道理；
要查重放轮次的失败，直接查 `engine.chat_messages`。

每个用户最多 3 条并发活跃流。保活心跳（`: ping`）每 15 秒发一次，
防止反向代理因空闲超时断开连接。

流前错误（第一个 SSE 字节写出之前的 HTTP 4xx/5xx）携带含 `code`、
`message`、`user_message` 字段的 JSON 响应体；`409 duplicate_in_progress` /
`409 duplicate_failed` 时还会带 `original_user_message_id`。
`duplicate_in_progress` 表示同一 `(session_id, client_msg_id)` 仍在生成中
（稍候重发即可）；`duplicate_failed` 表示那一轮已终态失败，同 id 重试永远
不会成功——换一个新的 `client_msg_id` 再发。完整错误码表见
[设计文档](superpowers/specs/2026-05-19-sse-streaming-chat-0.2-design.md#13-pre-stream-errors-http-status-json-body)。

**该端点仅限文本频道。** 传入语音频道或群 session 的 `session_id` 会在落库任何
一行之前被拒绝，返回 `409 wrong_channel` —— 它写的是文本频道消息，让这些行
落进语音会话会使两个频道在同一份 transcript 里交错。语音轮次请改用
[`POST /comp/voice/{session_id}/turn/stream`](#post-compvoicesession_idturnstream)，
群聊轮次请改用 [`POST /v2/comp/group/{group_id}/message/stream`](#群聊)。
这道闸与语音端点自己的闸对称：两个端点都不会写进对方的 session。

**约会与发送路由。** 本路由和异步路由在约会进行时还接受约会的子会话（`channel = 'activity'`）：约会的回合就发到那里。
角色有约会在进行时，她的 1:1 文字会话什么都不接收。下面这些拒绝都发生在写入任何东西之前：

| 状态码 | 代码 | 何时 |
|---|---|---|
| 409 | `activity_in_progress` | 角色有约会在进行，而这个会话是她的 1:1 文字会话之一；或者约会进行时又发来 `date` 动作，发到它的子会话也一样 |
| 409 | `activity_ended` | 这个会话是约会的子会话，约会已经结束 |
| 409 | `activity_settling` | 角色的约会已经结束，另一个请求正在结算它；稍后再发 |
| 409 | `choice_pending` | 角色任一会话里有待回答、未过期的生活选择时发来 `date` 动作 |
| 400 | `byoc_unsupported` | 在 BYOC 实例的会话上发 `date` 动作 |

一场已经结束、还没结算的约会，由下一条发到角色 1:1 文字会话的消息在那一回合开始之前结算；这次发送要等一次判官调用。
用会话里已有的 `client_msg_id` 发来的是重试，不管约会处在什么状态都按已存的结果回答。见 [activities.zh.md](activities.zh.md)。

一旦第一个 SSE 字节写出，终端错误以带内 `error` 帧的形式到达并关闭流；
此时 HTTP 响应已提交 `200 OK`。

**`error` 帧字段。** `code`、`retryable`、`message`、`user_message`，
外加自 v1.4.0 起的 `upstream_status` 与 `provider_code`，两者没有时省略。

```text
data: {"type":"error","code":"rate_limited","retryable":true,"message":"…","user_message":"…","upstream_status":429,"provider_code":"429"}
```

`upstream_status` 是 provider 自己的 HTTP 状态码，原样透传，只在 provider
确实应答过时才出现。网关层失败（超时、传输断开、解析失败）没有 provider
真正返回过的状态码，所以那种情形两个字段都不出现。`provider_code` 是
provider 响应体里带的错误码，有才出现。

`code` 现在由失败本身推导，不再写死，这让两个「早就声明、但从未被构造过」的
取值在 v1.4.0 第一次出现：

| 失败 | `code` |
|---|---|
| provider 答了 `429` | `rate_limited` **（新）** |
| provider 答了其它状态码 | `upstream_unavailable` |
| 网关 `open_timeout` / `total_timeout` / `idle_timeout` | `timeout` **（新）** |
| 网关 `config`（本地配置错误） | `internal` |
| 网关 `transport` / `decode` / `chain_exhausted` | `upstream_unavailable` |
| 整轮生成超出 `CHAT_QUEUE_GEN_TIMEOUT_SECS` 预算 | `generation_timeout` **（新）** |

请补上 `rate_limited`、`timeout`、`generation_timeout` 三个分支；三者都带
`retryable: true`，所以默认分支若报「永久失败」，现在就是错的。
`generation_timeout` 与 `timeout` 不同：`timeout` 是单次上游调用自己的网关层
截止线，`generation_timeout` 则是流式 detached 任务的整轮墙钟预算耗尽 ——
即便到目前为止每次上游调用都成功了，只是累计太慢，它也会触发。

**可选：tier 选择。** 请求体可附加 `tier` 字符串 ——
类型 `String`，正则 `^[a-z0-9_]{1,32}$`（格式错返回 `400`）。
从 `model_config.toml` 中选择对应 tier 的模型和 `allow_traits`
（`[tasks.chat_companion.tiers.<tier>]`）。tier 未知或缺省时
回退到任务默认块（会记录一条 warn 日志）。示例：

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "hi",
        "client_msg_id": "01J3333333333333333333333A",
        "tier": "gold"
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

**可选：单轮 prompt traits。** 请求体可附加 `prompt_traits` 数组 ——
详见 [prompt-traits.zh.md](prompt-traits.zh.md)。示例：

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "hi",
        "client_msg_id": "01J3333333333333333333333A",
        "prompt_traits": [
          {"tag": "nsfw_boost", "text": "<your injection text>"}
        ]
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

限制：最多 8 条，`tag` 满足 `[a-z0-9_]{1,32}`，`text` ≤ 2000 字符
（trim 后非空）。违反作为 pre-stream 错误返回 `400 BadRequest`。

**可选：记忆注入范围。** 请求体可附加 `memory_scope` 字符串，控制哪些
记忆层会被注入到 prompt 中。接受值：

| 值 | 注入内容 |
|-------|----------|
| `full` | 全部类别的观念 + 共享记忆 + 关系记忆 |
| `neutral_and_relationship` | 中性观念 + 共享记忆 + 关系记忆 **（默认）** |
| `relationship_only` | 仅关系记忆；不含观念和共享记忆 |
| `neutral_only` | 仅中性观念 |
| `insights_only` | 仅观念，全部类别 |
| `none` | 除界限外，不注入任何记忆 |

- **观念**是用户怎样看待人和事。中性的有 `values`、`life`、`friendship`、`world`、`taste`；`love` 和 `kink` 要 `full` 或 `insights_only`（见[洞察](insights.zh.md#聊天-prompt)）。
- **共享记忆**是关系扫描从用户与任何一个角色的对话里抽取、归入共享层、按相似度召回的记忆。扫描标成处境或健康的，作为记忆只属于听到它的那个角色。[去向只看标签](memory-layers.zh.md#dreaming)，而[世界系统](memory-layers.zh.md#还有谁读共享层)仍可能把其中的一些带给其他角色。
- **关系记忆**只属于这个角色：召回的用户原话，在 1:1 prompt 上还包括用户告诉过她的处境、这段关系的弧线、最新的片段、最相近的纪事和纪念日行（见[记忆层](memory-layers.zh.md#relationship_memories)）。
- 用户说过的**[界限](memory-layers.zh.md#limits)**在每个取值下都注入，`none` 也一样。

`memory_scope` 是上限。在它之内，这段关系的亲密度会再收窄注入的内容：`love` 和 `kink` 两类观念要 chemistry 线达到某一档，共享记忆和用户原话召回多少条也随较高的那一档增加。刚开始的关系拿到的是不受亲密度门控的观念（部署设定了[观念需要的来源](insights.zh.md#聊天-prompt)时，只有来源足够多的那些，每行再按概率显示）、用户的界限、用户告诉过这个角色的处境，以及一条用户原话；共享记忆一条也不召回。界限、处境行、弧线、片段和纪事不受门控，在任何档位都会渲染。见 [记忆层 → 亲密度门控](memory-layers.zh.md#亲密度门控)。

> **重要（#40 缓解措施）：** 默认的 `neutral_and_relationship` 有意比
> #40 之前的行为更窄（旧行为注入全部内容）。**省略 `memory_scope` 并不
> 等同于旧行为**——会应用收窄后的默认值。如需完整注入，请显式指定 `full`。

**可选：好感度注入范围。** 请求体可附加 `affinity_scope` 值，控制六个
好感度轴中哪些会被注入到 prompt 中。接受值：

- 具名预设：`"bond"` **（默认）** — warmth + intimacy + tension；
  `"chemistry"` — trust + intrigue + patience；`"bond_and_chemistry"` / `"full"` — 全部六轴；`"none"` — 不注入好感度。
- 轴数组：`["warmth", "trust", "intrigue", "intimacy", "patience", "tension"]` 的任意子集。

> **重要（#40 缓解措施）：** 默认的 `bond`（3 轴）有意比 #40 之前的行为
> 更窄（旧行为注入全部六轴）。**省略 `affinity_scope` 并不等同于旧行为**。
> 如需全轴注入，请显式指定 `"bond_and_chemistry"` 或 `"full"`。

> **1.3.0 起该字段不再影响计分。** 3.1 的写侧调向（1.2.1）已退役：
> `affinity_scope` 门控提示注入与 `length_score`，对计分没有任何影响。一轮记录下来的 `affinity_scope`
> 还决定这一对能不能被问到浪漫生活选择（见[浪漫相容](#post-v2compsessionsession_idlife-choiceschoice_id)）。详见
> [好感度模型 → Scope 调向：已退役](affinity-model.zh.md#affinityrs-与-scopers)。

同时使用两个字段的示例：

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "hi",
        "client_msg_id": "01J3333333333333333333333A",
        "memory_scope": "full",
        "affinity_scope": "bond_and_chemistry"
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

**可选：引用。** 请求体可附加 `reply_to_message_id` —— 本 session 内某条
`chat_messages` 行的 UUID，表示这一轮是在回复那条消息。解析成功时，被引用
那句会以 `[quote]` 块进入回复 prompt（原文、是角色还是用户说的、以及多久
之前说的），锚点记录在落库的用户行的 `metadata.reply_to_message_id` 上，
两条 history 路由都从那里回显。

**引用只是指向一句话，不回卷对话。** 带不带引用，历史窗口都是同样的最新
N 条，所以引用上周的某句话不会让模型丢掉这期间说过的任何内容。传了但解析
不到（id 不存在，或属于别的 session）同样不会让请求失败、也不改变上下文：
这一轮只是没有 `[quote]` 块，并在该行的 `metadata.reply_to_error` 写入
`"not_found"`。

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "等等，说回之前那个计划",
        "client_msg_id": "01J3333333333333333333333A",
        "reply_to_message_id": "3cc06c53-9d2e-4f8a-b3c1-0a1b2c3d4e5f"
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

**可选：用户所在地。** 三个可选字符串告诉 engine 用户在哪里。prompt 只读本轮带来的值，每一轮都要带上。（关系扫描会记住文字轮次最近带来的有效 `user_timezone`，用来给对话记录和纪事定日期；见[记忆层 → 关系记忆](memory-layers.zh.md#关系记忆)。）

- `user_timezone` — IANA 时区（`Asia/Taipei`）。prompt 中 `[now]` 的时钟先取角色自己的
  `art_metadata.timezone`，没有再取它，都没有才用 `Asia/Singapore`。它也决定用户那边的节日行：
  用户当地今天和之后六天的节日（`对方那边今天是平安夜；明天是Christmas Day。`），只陈述事实；
  这段关系的纪念日行（`今天是你们认识满 3 个月的日子。`）也由它决定，没有它就不出现。
  角色的生日行（`3 天后是你的生日。`）也按同一个角色时钟计日。
- `user_country` — ISO 3166-1 alpha-2（`TW`），客户端拿到什么就传什么。缺省时由
  `user_timezone` 推出；不认识就没有法定假日。
- `user_region` — 去掉国家前缀的 ISO 3166-2 行政区（`CA`、`ENG`），只在 `user_country`
  也传了时才读；不认识就退回全国一级。

非法值不会让这一轮失败：解析不了的时区当没传。原始值记在用户消息行的 metadata 里。

**可选：用户语言。** `user_language` 是用户阅读的语言，用 BCP 47 标签：`ja`、`pt-BR`、`zh-Hant`。中文请写明文字，
`zh-Hans` 或 `zh-Hant`；只写 `zh` 就由模型自己决定。[World Town](world-system.zh.md#用户的时钟与语言) 用它来写贴文和评论。
用户最新的 20 条消息都没带时，engine 从他们写的文字里识别。聊天 prompt 不读它：用户说什么语言，角色就用什么语言回。
只接受语言加可选的文字和地区，其他写法当没传，从不让这一轮失败；有效的值记在用户消息行的 metadata 里。
async 端点和群聊发送接受同一个字段。

**可选：用户性别。** `user_gender` 是用户的性别，`"male"` 或 `"female"`。只有画图合成器读它：进行中的事件里有一件是她和用户一起做的（`traveling_together`、`on_a_date` 或任何 `…_together` 种类，这一轮被接受的一起做的动作写入的那种也算），或者户外组、刺激组、激情组种类或自由潜水的[冷却期](life-events-needs.zh.md#一起做的动作的冷却期)正在进行时，合成器会被告知这个性别，图里画到用户时就按它画（见 [model-config.zh.md](model-config.zh.md#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)）；没写 `active` 的 `sex_together` 的 1:1 图里，它还决定谁主动（见[激情组](life-events-needs.zh.md#激情组)）。判官、回复 prompt、性向相容和任何门槛都不读它。其他值（包括不是字符串的值）按没传处理，从不让这一轮失败。async 端点同样接受它，改图端点不接受。它存在这一轮的队列行（`chat_turn_queue.params`）里，所以从队列跑的、或部署后复活的回合照样按请求画；合成器的审计 `inputs` 里以 `partner_gender` 记录它；用户消息行上不记录。

<a id="web-search"></a>
**可选：联网搜索。** `web_search: true` 让这一轮的回复可以上网查。默认 `false`。要不要查由模型决定：问昨晚的比赛会查，闲聊不会。查了的回合第一个 `delta` 来得更晚，也更贵：token 之外多一次搜索费。

```json
{ "content": "昨晚的决赛谁赢了", "client_msg_id": "01J…", "web_search": true }
```

这个开关是允许，不是保证：实际回复的模型和 provider [配置了搜索](model-config.zh.md#web-search)才会查，没配就照常回复，从不让这一轮失败。它对 [BYOK](byok.zh.md) 回复，以及所在世界没有互联网的角色（例如奇幻世界）不起作用。async 端点同样接受它，合并回答的一串消息取最新那条的值。群聊、语音和改图的端点不接受。

查到的网页 `[{"title": "…", "url": "https://…"}]` 通过 `sources` 帧发出，也写在这条回复的历史条目的 `sources` 上，async 客户端从那里读。她不会念链接，也不会报来源；要不要显示由客户端决定。它们是搜索返回的网页，不代表回复每一个都用到了。URL 一定是 `http` 或 `https`；标题是网页自己的文字，要按纯文本渲染。网页正文不保存。

节日有三个来源：13 个农历传统节日（`tyme4rs`，所有用户都有），所在国家的法定假日（`py-holidays-rs`，
补休日和政治类日子已去掉：国庆、建国、战争、革命、纪念日、选举），以及四个固定日期：02-14 情人节、
12-24 平安夜对所有人；01-01 新年快乐和 12-25 `Season's Greetings` 只在当天没有任何名字含 `New Year` / `Christmas` 时补上。
async 端点和图片编辑接受同样的三个字段。

**可选：OpenRouter audit 透传。** 请求体可附加 `audit` 对象，
原样作为 wire 级别的 `user` / `session_id` / `metadata` 发送给
OpenRouter —— 详见 [llm-audit.zh.md](llm-audit.zh.md)。示例：

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "hi",
        "client_msg_id": "01J3333333333333333333333A",
        "audit": {
          "user": "u_<hash>",
          "session_id": "conv_xyz",
          "metadata": { "feature": "chat", "plan": "pro" }
        }
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

限制：`audit.user` 与 `audit.session_id` ≤ 256 字符；`audit.metadata`
≤ 16 个 key，key 满足 `[A-Za-z0-9_.-]{1,64}`，value 必须是 string
且 ≤ 512 字符。违反作为 pre-stream 错误返回 `400 BadRequest`。

**可选：动作。** 请求体可以带 `action`，表示用户在说话之外对角色做的事。角色可能接受，也可能不接受；不接受时，这段关系在动作对应的每条线上最多降一档，goodwill 高时降得少，bond 档位高时 chemistry 也降得少（`give`、`gift`、刺激组的一起做的动作、`scuba_dive_together`、`surf_together`、`windsurf_together`、洗浴类的 `shower_together`、`bath_together`、`hot_spring_together` 和 `sauna_together`、`topless` 的 `ask_wear`，以及户外的 `jog_together`、`hike_together`、`fish_together`、`cycle_together`、`ride_horse_together`、`camp_together`、`farm_together` 和 `catch_fish_together` 动 bond；`hike_naked_together`、`ride_horse_naked_together`、`catch_fish_naked_together` 和带 `name` 的 `sex_together` 动 bond 和 chemistry；其余身体动作和自定义动作动 chemistry），被拒的 `tip`、`bluff`、`threaten`、`trick`、`challenge`、`bet`、`play_mahjong`、`play_poker`、`challenge_cooking`、`propose`、`break_up` 不降档，她的世界不允许的、因她的经期被拒的、因她正在交通工具上或因守在前景的 `temp_work`（见[中景](life-events-needs.zh.md#中景)）而被拒的一起做的动作也不降档，`unclothed` 里的 `ask_wear`、`strip`、`ask_strip` 和送衣服的 `gift`、`no_firearms` 里递来的 `gun`、`atlantis` 里递来的 `knife` 或 `gun`，以及 `no_underwear`、`no_outerwear`、`leaf_clothes` 里世界不让穿的款式的 `ask_wear` 同样不降档（见 [affinity-model.zh.md](affinity-model.zh.md)）。存下的回答还会挪动用户的 [fame](affinity-model.zh.md#fame)，即他所有关系共用的一个值：每次拒绝都扣 `0.01`，不管线上降没降；接受按动作加 `0.01` 到 `0.03`；`tip` 和 `break_up` 两头都不动它。

| `type` | 字段 |
|---|---|
| `give` | `item`：下表中的一类，必填；`name`：可选，1–32 字符；`quantity`：可选，1–99，默认 1 |
| `kiss`、`hug`、`touch`、`lick`、`french_kiss`、`hug_from_behind`、`tease`、`pat`、`wink`、`blink`、`ask_massage`、`photo`、`strip`、`ask_strip`、`shower_together`、`bath_together`、`body_wash_together`、`hot_tub_together`、`sauna_together`、`toilet_together`、`smoke_together`、`fall_asleep_together`、`walk_together`、`smoke_weed_together`、`jog_together`、`yoga_together`、`stargaze_together`、`ride_horse_together`、`streak_together`、`drink_together`、`hot_spring_together`、`fight_together`、`workout_together`、`swim_together`、`scuba_dive_together`、`surf_together`、`windsurf_together`、`cycle_together`、`hike_together`、`ski_together`、`adventure_together`、`play_with_fire_together`、`sing_together`、`free_dive_together`、`commit_crime_together`、`fish_together`、`ride_horse_naked_together`、`yoga_naked_together`、`hike_naked_together`、`hot_spring_naked_together`、`massage_together`、`massage_naked_together`、`disco_together`、`rock_climb_together`、`mushroom_together`、`sunbathe_together`、`view_house_together`、`hotpot_together`、`high_speed_rail_together`、`treat_meal`、`treat_milk_tea`、`ask_treat_meal`、`ask_treat_milk_tea`、`cook_together`、`spar_together`、`buy_car_together`、`camp_together`、`bbq_together`、`hunt_together`、`farm_together`、`catch_fish_together`、`catch_fish_naked_together`、`seafood_together`、`internet_cafe_together` | 无 |
| 每个一起做的动作和 `ask_wear`，在它们自己的字段之外 | `fkk`：可选，`true` \| `false`；放在其他动作上返回 `422`（见下） |
| `ask_dancing`、`dance_together`、`dance_naked_together` | 都可选：`style`，跳哪种舞：`ballroom`、`courtly`、`sexy`、`tiktok`、`house`、`hiphop`、`flamenco`、`oriental`、`indian`、`arabic`、`ballet`、`jazz`、`latin`、`tango`、`cossack`、`austronesian`、`indigenous`、`african`、`kpop`、`pole`、`folk`、`contemporary`、`geisha`、`disco`、`street`、`breaking`、`popping`、`locking`、`waacking`、`voguing`、`krump`、`shuffle`、`hula`、`turkish`、`taike`、`belly` 之一，或 `custom`；`name`：用户自己说的舞名，trim 后 1–32 字符，`style` 为 `"custom"` 时必填，其他舞风或不带舞风时不接受 |
| `ask_wear` | 都可选：`style`，换哪一身：`home`、`casual`、`sportswear`、`work_uniform`、`underwear`、`lingerie`、`swimsuit`、`formal`、`gown`、`military`、`favorite`、`folk`、`summer`、`winter`、`maid`、`kimono`、`qipao`、`hawaiian`、`towel`、`bathrobe`、`topless`、`pajamas`、`sexy_pajamas`、`hanfu`、`court_dress`、`yuppie`、`gentleman`、`jk_uniform`、`jersey`、`yukata`、`leaves`、`leaf`、`foam`、`ninja`、`samurai`、`nurse`、`nun`、`monk`、`naked_apron` 之一，或 `custom`；`name`：用户自己说的那身衣服，trim 后 1–32 字符，`style` 为 `"custom"` 时必填，其他款式或不带款式时不接受。请求里带了非空白的 `outfit` 时不接受 |
| `ask_wear_accessory` | `accessory`：`mask`、`necklace`、`earrings`、`lipstick`、`shoes`、`socks`、`stockings`、`hat`、`tattoo_sticker` 之一（必填）；`accessory` 放在其他动作上，或这个动作带 `style`、`name`、`fkk`，都返回 `422` |
| `sex_together` | 全部可选：`name`，做什么，去掉首尾空白后 1–100 字符，或 `name_base64`，同一内容的 UTF-8 文本的 base64（STANDARD），二者不能同时出现；`active`：`user` \| `persona`；`remain_clothing`：`false`（默认）\| `true` \| `{"active": …, "passive": …}`，每一方是 `full_naked` \| `half_naked` \| `{"custom": "…"}` \| `{"custom_base64": "…"}`，自定义文字的长度和解码规则与 `name` 相同；`ignore_orientation`：`false`（默认）\| `true`；`protection`：`true`（默认）\| `false`，不戴套（见下文的激情组） |
| `bluff`、`threaten`、`trick`、`challenge`、`bet`、`play_mahjong`、`play_poker`、`challenge_cooking` | 无 |
| `propose`、`break_up` | 无 |
| `custom` | `text`：必填，1–100 字符 |
| `custom_together` | `text`：必填，1–100 字符，校验与 `custom` 相同 |
| `tip` | `amount_usd`：必填，有限数值，`> 0` 且 `≤ 1_000_000_000` |
| `gift` | `kind`：`item` \| `clothing`（必填）；`name`：必填，1–64 字 |
| `date` | `duration`：`short`（1 小时）\| `mid`（4 小时），必填；`place`：必填，1–40 字；`content`：必填，1–120 字；两者都不能含换行或控制字符 |

**`give` 能递什么。** 消耗品会在角色身上留下余效（见下）。贵重物没有余效，也不会进她的物品清单；想让她收着，用 `gift`。`cash` 是当面递过去的现金，按张数计，只用于读回：带金额的是 `tip`，所以 `cash` 的 `give` 在流开始之前被拒（`422 unprocessable`，`message` 为 `action.item cash is not accepted; use tip`），已经存下的照原样读，历史路由也一样。`cuisine` 是一道正经的菜或一顿饭，`food` 是吃的东西。`dessert` 是甜点，`ice_treat` 是冰的甜品，`soup` 是一碗汤，`milk_tea` 是一杯奶茶。`instrument` 是一件乐器（乐器），`cassette`（录音带）、`cd`（CD）和 `vinyl`（黑胶唱片）各是一张这种介质的专辑。`shoes`（鞋）是一双鞋；送鞋和请她穿上 `shoes`（`ask_wear_accessory`）互不相干。有两个世界在判官之前拒收武器，不问判官，有没有 LLM 判官都一样，而且不降档：`no_firearms` 里递来的 `gun`，`atlantis` 里递来的 `knife` 或 `gun`（`art_metadata.setting` 是它，或是含它的数组；见[世界规则](life-events-needs.zh.md#世界规则)）。别的物品在每个世界都能送。

| 分组 | `item`（单位） |
|---|---|
| 消耗品 | `cigarette`（支）、`alcohol`（杯）、`medicine`（片）、`food`（份）、`soft_drink`（瓶）、`tea`（杯）、`coffee`（杯）、`herb`（包）、`cuisine`（道）、`dessert`（份）、`soup`（碗）、`ice_treat`（份）、`milk_tea`（杯） |
| 贵重物 | `watch`（块）、`gem`（颗）、`gold`（块）、`camera`（台）、`cash`（张）、`antique`（件）、`artwork`（件）、`handmade`（份）、`credit_card`（张）、`flower`（朵）、`jewelry`（件）、`car`（辆）、`motorcycle`（辆）、`boat`（艘）、`horse`（匹）、`bicycle`（辆）、`sports_car`（辆）、`off_road_vehicle`（辆）、`truck`（辆）、`necklace`（条）、`handbag`（个）、`book`（本）、`knife`（把）、`gun`（把）、`instrument`（件）、`cassette`（盒）、`cd`（张）、`vinyl`（张）、`shoes`（双） |

**`give` 的余效。** 被接受的消耗品会在这个 session 之后的 `min(quantity, 5)` 个文字回合里继续影响角色；接受它的那一回合不算在内。每个回合角色处在曲线上的某一步，档位 1–4：

| 回合数 | 前强：`cigarette`、`food`、`soft_drink`、`tea`、`cuisine`、`dessert`、`soup`、`ice_treat`、`milk_tea` | 后强：`alcohol` | 中间强：`medicine`、`coffee`、`herb` |
|---|---|---|---|
| 1 | 3 | 1 | 3 |
| 2 | 3 1 | 1 3 | 3 3 |
| 3 | 3 2 1 | 1 2 3 | 1 3 1 |
| 4 | 3 2 2 1 | 1 2 2 3 | 1 3 3 1 |
| 5 | 3 3 2 2 1 | 1 2 2 3 3 | 1 2 3 2 1 |
| 数量 > 5 | 4 3 3 2 1 | 1 2 3 4 4 | 1 3 4 2 1 |

一个回合指文字 session 或它的约会子会话里的一条用户消息；v3.4 之前的产品问答消息和语音通话不计数，也没有时间上限。这份状态会进判官、回复 prompt 和画图 composer，并经 `body_state` 帧和 [`GET /v2/comp/session/{session_id}/effects`](#get-v2compsessionsession_ideffects) 给到调用方。每种消耗品用自己的词说出档位，从最轻到最强：`milk_tea` 是 嘴里还留着奶香、喝得挺满足、甜得正舒服、喝得发腻。被拒绝的 give 没有余效。被接受的 `smoke_together`、`smoke_weed_together`、`drink_together` 或 `hotpot_together` 按一次给 1 份 `cigarette`、`herb`、`alcohol` 或 `cuisine`、不带 `name` 的 give 留下余效；被接受的 `treat_meal`、`ask_treat_meal`、`cook_together`、`bbq_together` 或 `seafood_together` 按 1 份 `cuisine`，`treat_milk_tea` 或 `ask_treat_milk_tea` 按 1 份 `milk_tea`。设计文档：[余效 spec](superpowers/specs/2026-10-12-given-item-lingering-effects-design.md)、[give 品类 spec](superpowers/specs/2026-10-13-give-categories-design.md)。

**递来她不用的东西。** 角色的 `art_metadata.smoking`、`alcoholic`、`drug`、`coffee`、`gluttony`、`sugar`、`hotpot`、`ice`、`milk_tea`、`cooking` 表示她抽不抽烟、喝不喝酒、用不用大麻、喝不喝咖啡、贪不贪吃、爱不爱吃甜、爱不爱吃火锅、爱不爱吃冰的、爱不爱喝奶茶、爱不爱下厨，`art_metadata.diet` 表示她是不是在节食（表在[下文](#post-v2compsessionsession_idevents)）。递 `cigarette`、`alcohol`、`herb`、`coffee`、`cuisine`、`dessert`、`ice_treat` 或 `milk_tea` 而对应的键为 `false` 时，或者她的 `diet` 为 `true` 而递的是 `food`、`cuisine`、`dessert` 或 `ice_treat` 时，engine 在判官运行之前掷一次。三次里有一次，这一轮照常进行。其余情况回应就是 `refuse`，不问判官，有没有 LLM 判官都一样：`action_response` 帧和两套历史接口返回的 `response` 都是 `refuse`，这次 give 不留余效，并像任何被拒的 give 一样让 bond 线降一档。判官会被告知这个结果（见 [model-config.zh.md](model-config.zh.md#taskspde_decision--opt-in-llm-pde-判断器)）。`smoke_together`、`smoke_weed_together` 或 `drink_together` 也这样掷，按一次给 1 份 `cigarette`、`herb` 或 `alcohol` 的 give；`treat_meal`、`ask_treat_meal`、`bbq_together` 或 `seafood_together` 按给 1 份 `cuisine`，`treat_milk_tea` 或 `ask_treat_milk_tea` 按给 1 份 `milk_tea`；`hotpot_together` 在 `hotpot` 为 `false`、`diet` 为 `true` 或 `fear_heat` 为 `true` 时掷，`cook_together` 在 `cooking` 为 `false` 或 `diet` 为 `true` 时掷（`gluttony` 两个都不管）；`ask_treat_meal` 和 `ask_treat_milk_tea` 在 `loves_money` 为 `true` 时也掷；不管几条理由成立都只掷一次。被拒时，`smoke_together`、`drink_together`、`hotpot_together`、`treat_meal`、`treat_milk_tea`、`ask_treat_meal`、`ask_treat_milk_tea`、`cook_together`、`bbq_together` 和 `seafood_together` 降 chemistry 线，`smoke_weed_together` 是刺激组动作，降 bond 线。习惯键为 `true` 或不写时从不掷，`diet` 为 `false` 或不写时也不掷，其他物品和其他动作也不掷；`soup` 从不掷，`milk_tea` 只看它自己的键，节食时不掷。

**社交动作。** `bluff`、`threaten`、`trick` 的回应表示她有没有中招：`accept` 是信了、被吓到了、上当了，`refuse` 是没信、没吃这一套、识破了。`challenge`、`bet` 的回应表示她接不接：`accept` 是应战了、答应打这个赌，`refuse` 是没应战、没答应。不判输赢；挑战或赌的是什么，由用户在这条消息里说。`play_mahjong`、`play_poker` 和 `challenge_cooking` 请她打一局麻将、打一局扑克或比一场厨艺，回应的读法相同：`accept` 是答应打麻将、答应打扑克、应战了，`refuse` 是没答应、没应战。判官和她的回复读到的是想和你打麻将、想和你打扑克、向你发起厨艺挑战。它们不写事件，所以没有图画牌局进行中的样子，也不判输赢。她的 `bet` 键为 `love` 或 `dislike` 时，两种牌局在判官之前掷一次；不读 `risky`，厨艺挑战什么都不掷（见下）。和所有动作一样，没有判定时算 `accept`。识破或不接都不降档，这一轮由亲密度判官照常评。

**脱衣服。** `strip` 是用户脱她的衣服，只有性向相容的一对才可能被接受：这一轮的 `affinity_scope` 含暧昧感轴，`memory_scope` 是什么都不影响。其余的 `strip` 在判官运行之前就判为拒绝，不问判官，有没有 LLM 判官都一样，并像任何被拒的身体动作一样让 chemistry 线降一档；[chemistry 到第 5 档的一对](life-events-needs.zh.md#chemistry-到第-5-档的一对)不拒，由判官决定。被接受的 `strip` 让她这一轮没穿衣服：穿着写成衣服被对方脱掉了，有指定 `outfit` 时写成「{outfit}」被对方脱掉了，进回复也进图。有出图能力时它像拍照一样回她的图（见下）。在没有衣服的世界里（`art_metadata.setting` 为 `"unclothed"`），`strip` 和 `ask_strip` 在判官运行之前就判为拒绝，不问判官，有没有 LLM 判官都一样，而且不降档（见[没有衣服的世界](life-events-needs.zh.md#没有衣服的世界)）。

**请她自己脱。** `ask_strip` 是 `strip` 的被动态：用户请她脱衣服，她自己动手。规则全部照 `strip`：性向不相容的一对（chemistry 没到第 5 档）在判官之前就判为拒绝，其余由判官决定，被拒降 chemistry，被接受且有出图能力时回她的图。被接受时脱到哪一步由这一对的 chemistry 档位决定，写成她这一轮的穿着，进回复也进图：档 1 自己脱了外套（指定了 `outfit` 时是 自己脱了外套，里面还穿着「{outfit}」），档 2 自己脱到只剩内衣，档 3 自己脱到只剩内裤，上身用手遮着（非女性角色是 自己脱到只剩内裤），档 4 自己全脱了，用手遮着，档 5 自己全脱了，不遮不掩；性向不相容的一对只有到第 5 档才走得到这里，脱到档 3 那一步。下一轮她照常穿着。在陆地上让她光着身子的一起做的事里，被接受的 `ask_strip` 或 `strip` 让怕冷的角色脱掉她留着的那件外套，直到这件事结束（见下文她在水里穿什么）。判官会被告知在这个档位答应意味着什么（见 [model-config.zh.md](model-config.zh.md#taskspde_decision--opt-in-llm-pde-判断器)）。

**请她换衣服。** `ask_wear` 请她换上一身衣服：一个 `style`，`custom` 加用户自己说的 `name`，或者不带款式，换什么由她挑。款式按动作自己的那张表来核对：只属于舞风的名字放在 `ask_wear` 上是未知款式，只属于衣服款式的名字放在舞蹈动作上也是未知款式，都返回 `422`；`folk`（在舞蹈上是 民族舞，在 `ask_wear` 上是 民族服装）和 `custom` 两边都有效。不是 `custom` 却带了 `name`，以及 `ask_wear` 和非空白的 `outfit` 一起发，也返回 `422`（两者只能有一个给她定穿着）。每个款式属于一个动作分组，分组像一起做的动作那样决定它的规则：`underwear`、`towel`、`leaves`、`leaf`（身上只用几片树叶遮着，别的什么都没有）、`foam`（身上只用泡沫遮着，别的什么都没有）和 `naked_apron` 属于天然组（`naturism` 键会掷，`underwear` 在 `underwear` 键为 `love` 或 `dislike` 时改掷 `underwear` 键；她的回复用 `emotional` 语气），`lingerie` 和 `sexy_pajamas` 属于激情组（性向不相容的一对在判官之前就被拒，判法和 `strip` 相同，除了 chemistry 到第 5 档没有办法越过；过了这道门槛，`lingerie` 在 `underwear` 键为 `love` 或 `dislike` 时按它掷；她的回复用 `emotional` 语气），`topless` 属于刺激组（`risky` 键会掷），其余款式、`custom` 和不带款式都属于一般组。被拒时降 chemistry，`topless` 降 bond。在 `unclothed` 里，带不带款式，每个 `ask_wear` 都在判官之前被拒，不降档（见[没有衣服的世界](life-events-needs.zh.md#没有衣服的世界)）。另有三个世界以同样的方式拒掉各自规矩不留的款式：`no_underwear` 拒 `underwear` 和 `lingerie`；`no_outerwear` 拒 `underwear`、`lingerie`、`sexy_pajamas`、`swimsuit`、`bathrobe`、`towel` 之外的每个款式；`leaf_clothes` 拒 `leaves` 和 `leaf` 之外的每个款式。后两个连 `custom` 也拒，不带款式的请求三个都不拒；她的世界里同时有其中几个时，只剩每条规矩都留下的款式（见[世界规则](life-events-needs.zh.md#世界规则)）。它不写事件，被接受也不是 `erotic` 时刻。有出图能力时，被接受的这一轮回她的图，图里照这次请求穿，盖过正在进行的事件。之后最多 45 分钟里，在更新的图存下另一身之前，她的回复都带着换上的这一身；这段时间里用户开始的一起游泳、晒日光浴、水肺潜水、冲浪、玩帆板、泡温泉或蒸桑拿，泳衣、浴巾会一直穿着，浴袍和日式浴衣则在泡温泉和蒸桑拿时穿着（见下文她在水里穿什么）。带 `fkk: true` 时，被接受的这一轮她把这一身穿成解开一半（见下文 fkk）。历史接口按发来的样子返回 `style` 和 `name`。各款式的措辞和分组见 [life-events-needs.zh.md](life-events-needs.zh.md#请她换衣服)；图里她穿什么由谁写，见 [model-config.zh.md](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)。

**请她戴上配饰。** `ask_wear_accessory` 请她在身上这身衣服之外戴上一样配饰：`mask`（口罩）、`necklace`（项链）、`earrings`（耳环）、`lipstick`（口红）、`shoes`（鞋子）、`socks`（袜子）、`stockings`（丝袜）、`hat`（帽子）或 `tattoo_sticker`（纹身贴纸）。衣服不变。它属于一般组：没有哪个世界拒绝它，`unclothed` 和带服装规则的世界也一样；被拒时 chemistry 降一档。只有一个角色卡键掷它：`art_metadata.jewelry` 为 `love` 或 `dislike` 时，掷 `necklace` 和 `earrings`（见下文她爱什么、不爱什么）。判官读到的请求用这样配饰自己的动词：想让你戴上项链、想让你涂上口红、想让你穿上鞋子（袜子、丝袜）、想让你戴上帽子、想让你贴上纹身贴纸；接受即那个动词（戴上、涂上、穿上、贴上），拒绝是 不戴、不涂、不穿 或 不贴。它不放置事件，也不要求她有这样东西。有出图能力时被接受，这一轮回复她的图。被接受时，不论出不出图，她这一轮的穿着是一个底子加上配饰：女仆装，戴着项链（涂着口红、穿着鞋子、穿着袜子、穿着丝袜、戴着帽子、贴着纹身贴纸）。底子按顺序取第一个有值的：引擎为这一轮定的穿着（水里、裸体事件、激情组动作、没有衣服的世界）、45 分钟内存下的那身穿着、服装管家的回答；底子是存下的那身时不问服装管家。底子里已经有这句话的，保持原样；没有底子时不写穿着。这张图照常存下这一行，所以之后的回复和图带着那身穿着多久，就带着这样配饰多久；再要一样配饰就接在后面，之后的 `ask_wear` 会换掉整行。底子是引擎为事件定的穿着时，配饰只在这一轮。`ask_wear_accessory` 和非空白的 `outfit` 一起发，返回 `422`（`action ask_wear_accessory takes no outfit`）。历史接口按发来的样子返回 `accessory`。

**舞风。** `ask_dancing`、`dance_together`、`dance_naked_together` 可以用 `style` 说明跳哪种舞（`custom` 时再带 `name`）。舞风只进文案：它会告诉判官和她（想和你一起跳探戈、想看你跳「竹竿舞」），写在舞蹈事件持续期间的那一行和图的状态里，不改任何规则。历史接口按发来的样子返回 `style` 和 `name`。各舞风的措辞见 [life-events-needs.zh.md](life-events-needs.zh.md#舞风)。

**她爱什么、不爱什么。** 十个角色卡键 `art_metadata.dance`、`naturism`、`risky`、`bet`、`underwear`、`fighting`、`camping`、`sea_activities`、`water`、`jewelry`（各为 `"love"`、`"neutral"` 或 `"dislike"`）会在判官之前对它们管的动作掷一次：`dance` 管 `ask_dancing` 和 `dance_together`，`naturism` 管天然组的每个一起做的动作和 `underwear`（`underwear` 键为 `love` 或 `dislike` 时除外）、`towel`、`leaves`、`leaf`、`foam`、`naked_apron` 的 `ask_wear`（`battle_maidens` 和 `body_cult` 里为 `neutral` 或不写的 `naturism` 读作 `love`；`unclothed` 里它一个都不管，见[她的世界](life-events-needs.zh.md#她的世界)），`risky` 管刺激组的每个一起做的动作（`adventure_together`、`commit_crime_together`、`play_with_fire_together`、`fight_together`、`toilet_together`、`smoke_weed_together`、`ski_together`、`disco_together`、`rock_climb_together`、`mushroom_together`、`spar_together`、`hunt_together`、`streak_together`）和 `topless` 的 `ask_wear`（在 `crime_city` 里，`neutral` 或不写的 `risky` 读作 `love`）；`bet` 在为 `love` 或 `dislike` 时管打赌，否则打赌归 `risky`；`bet` 在为 `love` 或 `dislike` 时也管 `play_mahjong` 和 `play_poker`，否则它们什么都不掷；`fighting` 同样在为 `love` 或 `dislike` 时管 `fight_together` 和 `spar_together`，否则它们归 `risky`；`camping` 管 `camp_together`；`underwear` 在为 `love` 或 `dislike` 时管 `underwear` 和 `lingerie` 的 `ask_wear`；`sea_activities` 在为 `love` 或 `dislike` 时管 `surf_together`、`windsurf_together` 和 `scuba_dive_together`；`water` 在为 `love` 或 `dislike` 时管 `swim_together`；户外组的动作没有自己的键来管时都归 `outdoorsy`（`outdoor` 读作 `love`，`indoor` 读作 `dislike`），它也为 `neutral` 时三个海上动作归 `risky`；`jewelry` 在为 `love` 或 `dislike` 时管递来的 `jewelry`、`necklace` 或 `gem`（排在 `loves_money` 前面），以及 `necklace` 或 `earrings` 的 `ask_wear_accessory`。`art_metadata.loves_stealing: true`（在 `crime_city` 里是除 `false` 外的任何取值）把 `commit_crime_together` 读作 `love`，代替 `risky`。`art_metadata.loyal: true`（在 `jianghu` 里是除 `false` 外的任何取值）在 `fighting` 为 `neutral` 时把 `fight_together` 读作 `love`，代替 `risky`；它不管 `spar_together`。`art_metadata.loves_money: true`（在 `boom_years` 里是除 `false` 外的任何取值）把 `tip` 和递来的贵重物品（见上）读作 `love`，其中 `jewelry`、`necklace` 和 `gem` 只在 `jewelry` 为 `neutral` 时；它也是 `ask_treat_meal` 和 `ask_treat_milk_tea` 习惯掷骰的又一条理由（见上），用户自己请客的 `treat_meal` 和 `treat_milk_tea` 不算。`fear_cold: true` 让 `ski_together` 的取值降一级，`fear_heat: true` 让 `hot_spring_naked_together` 的取值降一级，并把 `sauna_together`、`hot_spring_together` 和 `sunbathe_together` 读作 `dislike`；`hotpot_together` 把 `fear_heat` 当作它习惯掷骰的又一条理由（见上）。不管谁管，一个动作只掷一次。`love` 时三次里有两次她直接答应，不问判官；`dislike` 时三次里有两次她直接拒绝，和递来她不用的东西被拒一样，代价照该动作被拒的代价算。其余情况，以及 `neutral` 或没有这个键时，由判官决定。判官之前就拒绝的规则（性向不相容、她的世界、她的经期、她的关系状态）排在前面，`smoke_weed_together` 的习惯掷骰也一样：它没有拒绝时才掷 `risky`。不戴套的 `sex_together` 也照这样掷一次，掷的是 `risky` 和 `is_virgin` 合起来的结果（见下文的激情组）。没有被规则拒掉、喜好掷骰也没有定下来的动作，再按这段关系的 [goodwill](affinity-model.zh.md#goodwill) 和用户的 [fame](affinity-model.zh.md#fame) 合起来掷一次：令 `net = 0.3 × goodwill + 0.3 × fame`，高于 0 时，她以 `net` 的概率答应；低于 0 时，她以 `|net|` 的概率拒绝，代价照该动作被拒的代价算。`fkk` 确实让这一对脱了衣服的回合和任何 `sex_together` 只按 goodwill 掷，她的周期还会改变 `sex_together` 的那一掷（见下文的激情组和 [goodwill 改变什么](affinity-model.zh.md#goodwill-改变什么)）；`break_up` 和 `propose` 交给判官。见 [life-events-needs.zh.md](life-events-needs.zh.md#她爱什么不爱什么)。

**激情动作。** `french_kiss`、`tease`、`lick`、`touch` 和 `ask_massage`（用户请她给用户按摩）带激情属性。性向不相容的一对发来的这类动作，按和 `strip` 相同的标准判定，在判官运行之前就判为拒绝，不问判官，有没有 LLM 判官都一样，并像任何被拒的身体动作一样让 chemistry 线降一档；没有任何字段能让它越过这道门槛，只有 chemistry 到第 5 档才不拒（见 [chemistry 到第 5 档的一对](life-events-needs.zh.md#chemistry-到第-5-档的一对)）。被接受时，她的回复可能用 `erotic` 语气（见下）。这几种都不写事件，也都不是出图回合。规则见 [life-events-needs.zh.md](life-events-needs.zh.md#激情属性)。

**一起做的动作。** `shower_together`、`bath_together`、`sauna_together` 是请她和用户一起淋浴、泡澡、蒸桑拿；另有六十种请她和用户一起做别的事（见下表），`custom_together` 请她做用户说的那件事（见下）。每种都属于一个组（一般组、天然组、刺激组、户外组或激情组），组决定她的回复是否用 `emotional` 语气、图里她穿什么，以及（除下面点名的动作和种类外）被拒的代价和 chemistry 下降是否结束事件（见[一起做的动作的分组](life-events-needs.zh.md#一起做的动作的分组)）。由判官决定。被拒时，刺激组动作（`adventure_together`、`commit_crime_together`、`play_with_fire_together`、`fight_together`、`toilet_together`、`smoke_weed_together`、`ski_together`、`disco_together`、`rock_climb_together`、`mushroom_together`、`spar_together`、`hunt_together`、`streak_together`）、户外组的 `scuba_dive_together`、`surf_together` 和 `windsurf_together`，`shower_together`、`bath_together`、`hot_spring_together` 和 `sauna_together`（一起洗澡是日常的活动，没有性的含义），以及 `jog_together`、`hike_together`、`fish_together`、`cycle_together`、`ride_horse_together`、`camp_together`、`farm_together`、`catch_fish_together` 降 bond；天然组的对应动作 `hike_naked_together`、`ride_horse_naked_together`、`catch_fish_naked_together`，以及带 `name` 的 `sex_together`，降 bond 和 chemistry；其余一起做的动作降 chemistry，`body_wash_together` 和 `hot_tub_together` 也在其中。性向不相容的一对发来的 `sex_together`，和 `strip` 一样（除非带 `ignore_orientation: true`，或这一对的 chemistry 到了第 5 档，见 [life-events-needs.zh.md](life-events-needs.zh.md#chemistry-到第-5-档的一对)），这样的一对在第 5 档以下发来的 `body_wash_together` 或 `hot_tub_together`（没有字段能越过这道门槛），以及机器角色（`art_metadata.species` 为 `"robot"` 或 `"android"`）收到的 `toilet_together`，在判官运行之前就判为拒绝，不问判官，有没有 LLM 判官都一样。写入的事件不属于角色那个世界的一起做的动作也一样：世界（`art_metadata.setting`，不写按 `"modern"`）里没有对应事件的角色收到的 `fight_together`、`cycle_together`、`disco_together`、`hot_tub_together`、`view_house_together`、`high_speed_rail_together` 或 `buy_car_together`（见[她的世界](life-events-needs.zh.md#她的世界)），以及没有厕所的 `no_toilets` 里的 `toilet_together`（见[世界规则](life-events-needs.zh.md#世界规则)）；这样的拒绝哪条线都不降。没有武器的 `atlantis` 没有 `fighting_together`，不管卡上旁边还写了哪个世界。其余的，包括天然组的其他动作，都没有这类规则：天然组不是浪漫行为，所以任何一对都交给判官决定，没有 LLM 判官或判官调用失败时按接受处理。她的经期里（见[她的周期](life-events-needs.zh.md#她的周期)），上述规则没有拒掉的 `sex_together`，以及在水里做的一起做的动作（`swim_together`、`scuba_dive_together`、`surf_together`、`windsurf_together`、`hot_spring_together`、`shower_together`、`bath_together`、`body_wash_together`、`hot_tub_together`、`free_dive_together`、`hot_spring_naked_together`），要在判官之前掷一次：三次里有两次被拒，不问判官，有没有 LLM 判官都一样，这样的拒绝哪条线都不降；其余那一次照平常由判官决定。被接受的动作写入一个事件，与她存下的回答在同一个事务里写入，以用户那条消息为键，所以重新驱动的回合只写一次。除 `asleep_together` 是 1 到 4 小时外，每种都持续 30 分钟：

| 动作 | 事件 |
|---|---|
| `shower_together` | `showering_together` |
| `bath_together` | `bathing_together` |
| `body_wash_together` | `body_washing_together` |
| `hot_tub_together` | `hot_tub_together` |
| `sauna_together` | `sauna_together` |
| `toilet_together` | `using_toilet_together` |
| `smoke_together` | `smoking_together` |
| `fall_asleep_together` | `asleep_together` |
| `sex_together` | `having_sex_together` |
| `walk_together` | `walking_together` |
| `smoke_weed_together` | `smoking_weed_together` |
| `jog_together` | `jogging_together` |
| `yoga_together` | `yoga_together` |
| `stargaze_together` | `stargazing_together` |
| `ride_horse_together` | `horse_riding_together` |
| `streak_together` | `streaking_together` |
| `drink_together` | `drinking_together` |
| `hot_spring_together` | `hot_spring_together` |
| `fight_together` | `fighting_together` |
| `workout_together` | `working_out_together` |
| `swim_together` | `swimming_together` |
| `scuba_dive_together` | `scuba_diving_together` |
| `surf_together` | `surfing_together` |
| `windsurf_together` | `windsurfing_together` |
| `cycle_together` | `cycling_together` |
| `hike_together` | `hiking_together` |
| `ski_together` | `skiing_together` |
| `dance_together` | `dancing_together` |
| `adventure_together` | `adventuring_together` |
| `play_with_fire_together` | `playing_with_fire_together` |
| `sing_together` | `singing_together` |
| `free_dive_together` | `free_diving_together` |
| `commit_crime_together` | `committing_crime_together` |
| `fish_together` | `fishing_together` |
| `ride_horse_naked_together` | `naked_horse_riding_together` |
| `yoga_naked_together` | `naked_yoga_together` |
| `hike_naked_together` | `naked_hiking_together` |
| `hot_spring_naked_together` | `naked_hot_spring_together` |
| `dance_naked_together` | `naked_dancing_together` |
| `massage_together` | `massaging_together` |
| `massage_naked_together` | `naked_massaging_together` |
| `disco_together` | `disco_together` |
| `rock_climb_together` | `rock_climbing_together` |
| `mushroom_together` | `eating_mushrooms_together` |
| `sunbathe_together` | `sunbathing_together` |
| `view_house_together` | `house_viewing_together` |
| `hotpot_together` | `eating_hotpot_together` |
| `high_speed_rail_together` | `on_high_speed_rail_together` |
| `treat_meal` | `eating_together` |
| `treat_milk_tea` | `drinking_milk_tea_together` |
| `ask_treat_meal` | `eating_together` |
| `ask_treat_milk_tea` | `drinking_milk_tea_together` |
| `cook_together` | `cooking_together` |
| `spar_together` | `sparring_together` |
| `buy_car_together` | `car_buying_together` |
| `camp_together` | `camping_together` |
| `bbq_together` | `barbecuing_together` |
| `hunt_together` | `hunting_together` |
| `farm_together` | `farming_together` |
| `catch_fish_together` | `catching_fish_together` |
| `catch_fish_naked_together` | `naked_catching_fish_together` |
| `seafood_together` | `eating_seafood_together` |
| `internet_cafe_together` | `at_internet_cafe_together` |
| `custom_together` | `custom_together` |

`having_sex_together` 和 `asleep_together` 是插曲，其余每种都是[冷却期](life-events-needs.zh.md#一起做的动作的冷却期)：期间不抽任何事件，开始它的那一回合之后，除了场景主管和场景秘书的 prompt（户外组、刺激组、激情组的种类和自由潜水），没有 prompt 再提它。任何一种开始时，正在进行的插曲和冷却期结束，背景继续；让得开的[中景](life-events-needs.zh.md#中景)事件不结束，退到后面继续。这些事件都不让她离线：`asleep_together` 期间她也照常回复。在约会里被接受时什么都不写：约会的 `on_a_date` 保持原样，约会继续。`having_sex_together` 和 `asleep_together` 持续期间在 [`GET …/effects`](#get-v2compsessionsession_ideffects) 里以 `event` 出现；冷却期里 `event` 是 `null`。有出图能力时，被接受的这一回合回她的图（见下），图里画的就是这个事件。被接受的 `smoke_together`、`smoke_weed_together` 或 `drink_together` 在习惯掷骰（见上）、挪动的需求和余效（见上）这三件事上算作给了 1 份 `cigarette`、`herb` 或 `alcohol` 的 `give`，此外都不算：被拒的 `smoke_together` 和 `drink_together` 降 chemistry，不降 bond，`smoke_weed_together` 是刺激组动作，被拒时降 bond。被接受的 `hotpot_together` 在挪动的需求和余效上算作给了 1 份 `cuisine` 的 `give`，它的习惯掷骰看 `hotpot`、`diet` 和 `fear_heat`（见上）。`treat_meal` 和 `treat_milk_tea` 是用户请她吃饭、喝奶茶，`ask_treat_meal` 和 `ask_treat_milk_tea` 是请她请用户，`cook_together` 是请她和用户一起下厨：都是一般组、要掷习惯骰的动作，和 `drink_together`、`hotpot_together` 一样。被接受的吃饭或下厨算作给了 1 份 `cuisine`，喝奶茶算作给了 1 份 `milk_tea`，不管谁付钱，用于挪动的需求和余效，除 `cook_together` 外也用于习惯掷骰；`cook_together` 的习惯掷骰看 `cooking` 和 `diet`（见上）。不管谁付钱，事件读来都一样（和对方一起吃饭、和对方一起喝奶茶），谁付钱写在动作的话里。`spar_together` 是两人之间友好的过招，刺激组动作，每个世界都适用；在 `battle_maidens` 里它和 `fight_together` 一样会撕破她的衣服。`buy_car_together` 只在有 `car_buying_together` 的世界里适用，什么都不给她，`loves_money` 也不读它。`camp_together` 是户外动作，被拒降 bond。被接受的 `bbq_together` 和 `treat_meal` 一样，在习惯掷骰、需求和余效上算作给了 1 份 `cuisine` 的 `give`。`hunt_together` 是刺激组动作，不撕破任何衣服。这五种都不在水里，也都没有天然组的对应动作。`farm_together` 和 `camp_together` 一样是户外动作。`catch_fish_together` 是用网、用笼或徒手抓鱼（用钓竿钓是 `fish_together`）：和 `hike_together` 一样是户外动作，不是水里的动作。`catch_fish_naked_together` 是它在天然组的对应动作，就像 `hike_naked_together` 之于 `hike_together`：掷 `naturism`，语气开启时她的回复用 `emotional`，被拒降 bond 和 chemistry。被接受的 `seafood_together` 和 `bbq_together` 一样，在习惯掷骰、需求和余效上算作给了 1 份 `cuisine` 的 `give`。这四种都不绑定世界，也都不在水里。`windsurf_together` 和 `surf_together` 的规则相同，只是说法是它自己的（想和你一起玩帆板、和对方一起玩帆板）：户外组动作，每个世界都适用，在水里，照泳装阶梯穿；它没有天然组的对应动作。`body_wash_together` 是两人用自己的身体帮彼此搓洗的泡泡浴（想和你一起洗泡泡浴，用身体帮彼此搓洗），`hot_tub_together` 是两人一起泡按摩浴缸（想和你一起泡按摩浴缸）：都属于激情组，带有性的含义，所以性向不相容的一对会被拒（见上），被拒降 chemistry，chemistry 下降会结束它们的事件（见下）；判官之前不掷喜好键，engine 也不为这两种写穿着。`body_wash_together` 每个世界都适用；`hot_tub_together` 只在有它的世界里适用，也就是能蹦迪的世界。规则见 [life-events-needs.zh.md](life-events-needs.zh.md#一起淋浴泡澡和蒸桑拿)。

**fkk。** 一起做的动作可以带 `fkk: true`，请她和用户脱着做；`ask_wear` 也可以带，请她把那一身穿成解开一半；`false` 等同于不写。任何其他动作带这个键，不论取什么值，都在流开始之前被拒：`422 unprocessable`，`message` 为 `action.fkk is only for together actions and ask_wear`。被接受的请求把这个键存在用户行 `metadata.action` 里、紧挨着动作（`{"type": "jog_together", "fkk": true}`），只在值为 `true` 时才写；async 路由把它随队列带过去，两套历史路由都随动作一起返回。`fkk` 只改变判官、她的回复和出图这条线（场景主管、服装管家、合成器）被告知的内容，别的都不动：组、被拒的代价、taste 掷骰、判官之前就拒绝的每条规则、经期掷骰、语气门槛和事件时长，都和不带它的动作一样，她接不接受仍由判官决定。在 `unclothed` 里它不改变她穿什么：她始终是 什么都没穿（见[没有衣服的世界](life-events-needs.zh.md#没有衣服的世界)）。脱到什么程度，看这个动作和它写入的种类：

| 动作 | `fkk: true` |
|---|---|
| `jog_together`、`hike_together`、`scuba_dive_together`、`hot_spring_together`、`yoga_together`、`ride_horse_together`、`dance_together`、`massage_together` 或 `catch_fish_together`（有赤身对应种类的那几种），性向相容的一对或 [chemistry 到第 5 档的一对](life-events-needs.zh.md#chemistry-到第-5-档的一对)发来 | 解开一半：她身上的衣服还穿着，解开了一半 |
| 同样这九种，其他的一对发来 | 忽略：她的回复、事件的那一行和图都和不带 `fkk` 的动作一样 |
| 其余的一起做的动作，除了激情组和天然组的，以及 `streak_together`（`custom_together`、`sauna_together`、`swim_together`、`ski_together`、`surf_together` 和 `windsurf_together` 也在其内），任何一对 | 两人都不穿 |
| 天然组的动作、`streak_together`、`body_wash_together` 或 `hot_tub_together` | 忽略，不论取什么值：哪个值都不算错 |
| `ask_wear`，`topless`、`leaf` 和 `foam` 以外的款式，性向相容的一对或 chemistry 到第 5 档的一对发来 | 解开一半，只在被接受的这一轮：她换上的那一身解开了一半 |
| 其他的一对发来的 `ask_wear`，或 `topless`、`leaf`、`foam` | 忽略：请求照不带它的来 |
| `sex_together` | 见下面它自己的表 |

解开一半时，她的 `[此刻穿着]`（图里和回复的穿着一行都是）读作 `{base}，解开了一半`。base 是不带 `fkk` 时她会穿的：水给她的泳装或浴巾、她带进水里的那一身，干地上的种类则是请求的 `outfit`、服装管家或她带着的穿着给出的衣服；这些都没有时读作 衣服；base 已经是 什么都没穿（阶梯的最高一档）时保持原样。两人都不穿则在所有来源之上读作 什么都没穿，蒸桑拿的那一句也不例外。这一对相不相容，用的是 `strip` 用的那个判断，取自请求自己的 scope：解开一半只给性向相容的一对或 chemistry 到第 5 档的一对，两人都不穿则任何一对都行。这一行是图里唯一说到解开一半的地方，说的只是她：payload 里没有任何一处写对方穿什么，对方由合成器按这项活动来穿。这行字到的是文字模型，要靠它写成图像模型看得懂的具体衣物状态：内置的 composer prompt 已经带了这句话，用自己 composer prompt 的部署需要加上同样一句（见 [model-config.zh.md](model-config.zh.md#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)）。

带 fkk 的动作和事件，在模型读到的文字里带一个后缀。两人都不穿的，谁读都是 `（天体，两人都不穿衣服）`：判官的 `[用户动作]` 和 `[近期事件]`、她回复里对这个动作的转述、历史行和事件的标签（她的状态块和图的 `[此刻状态]`）。解开一半的，按谁来读而不同：判官的 `[用户动作]` 和 `[近期事件]` 读到 `（天体，衣服还穿着，只解开一半）`；她的回复在历史行的动作标记、对这个动作的转述和状态块里的事件标签上读到 `（天体）`，其余由她的穿着一行来说；图的 `[此刻状态]` 和 `[对方最新消息]`（服装管家读到的也一样），以及每一份对话记录（判官的那份、图的 `[最近场景]` 和约会的那份），读到的是不带后缀的普通动作。做梦扫描和故事导演读到的是不带它的活动：记忆留下的是活动，不是脱不脱。事件行指向发出请求的那条用户消息，`fkk` 从那里读回，所以第一轮之后凡是说到这个事件的地方，都按同样的方式写：冷却期里是场景任务，`asleep_together` 期间是每个读取方。脱只在开始事件的那一回合生效，`asleep_together` 则在进行期间一直生效。开始那一回合的图把图里的样子（解开一半也在内）存为她的穿着，换衣服之前她一直这样穿（见[这一行会存下](life-events-needs.zh.md#这一行会存下)）；图的审计 `inputs.clothing` 留的是 base。带 `remain_clothing: true` 的 `sex_together`，不论带不带 `fkk`，那一行本身就是引擎给她写的穿着，所以 `inputs.clothing` 记的就是图里的那一行，`clothing_source` 为 `engine`，她存下的穿着里没有它。被接受的 `ask_wear` 让这一轮按所求的穿，带 fkk 的事件的冷却期里也和平时一样。

放在 `ask_wear` 上，这个键不留下任何持续的东西。请求的措辞和别的动作一样带后缀：判官读到 想让你换上女仆装（天体，衣服还穿着，只解开一半），她的回复和它的历史行读到 想让你换上女仆装（天体），服装管家、合成器和对话记录读到不带后缀的请求；被接受时，这一轮的 `[此刻穿着]` 和她回复的穿着一行，读作请求给出的那一身后面接解开一半的那一行，请求没给出时读 衣服。图的 `inputs.clothing`、她存下的穿着和之后的每一轮记的都只是那一身本身，带进水里的那一身也是原样带进去（见[请她换衣服](life-events-needs.zh.md#请她换衣服)）。

对 `sex_together`，`fkk` 不加后缀，而且只有和 `remain_clothing: true` 一起才有作用：`remain_clothing: true` 让她保持用户提出时的样子，`fkk` 把那一身解开一半。两者都写进她的 `[此刻穿着]`（图里，以及 1:1 回合里她回复的穿着一行），和图的 `[亲密]` 里用户那一方，任何一对都一样，带 `ignore_orientation` 的也是（见[激情组](life-events-needs.zh.md#激情组)）：

| `remain_clothing` | `fkk` | 她 | 用户 |
|---|---|---|---|
| `false`（默认） | 任何值 | 什么都没穿 | 什么都没穿 |
| `true` | 不写或 `false` | 她原来穿的；不知道时是 穿着衣服 | 她什么都没穿时也是 什么都没穿；否则是 穿着衣服 |
| `true` | `true` | 她原来穿的，后面接 `，解开了一半`；什么都没穿、半裸 和已经解开一半的那一行保持原样；不知道时是 `衣服，解开了一半` | 她什么都没穿时也是 什么都没穿；否则是 `衣服，解开了一半` |
| `{"active": …, "passive": …}` | 任何值 | 照给的她那一方 | 照给的用户那一方 |

她原来穿的，从用户提出的那条消息发出时正在进行的事件里读，这件事的事件持续期间每一轮都重新读，不另存。按默认值的 `sex_together` 之后，以及请求带了 `fkk` 的 `asleep_together` 期间，是 什么都没穿；分别给了双方穿着的 `sex_together` 之后，是她那一方；本身就带 `remain_clothing: true` 的 `sex_together` 之后，是那一次图里她的样子；其余情形（冷却期也算）是她存下的穿着，前提是那条消息发出时它还在 45 分钟的窗口内，一起做的动作之后就是那个动作开始时给她穿的。`art_metadata.fear_cold` 为 `true` 的角色，图里披着外套的地方就是外套那一行 `身上只披着一件外套，里面什么都没穿`，除非那以后有被接受的 `ask_strip` 或 `strip` 把外套脱掉。`remain_clothing: true` 带着这件外套，从不另外披一件新的，`fkk` 不动它，这次动作期间被接受的 `ask_strip` 或 `strip` 把它脱掉（见[那件外套](life-events-needs.zh.md#那件外套)）。

**用用户自己的话一起做。** `custom_together` 带一个 `text`，请她和用户一起做这件事。判官之前没有任何规则把它判掉，被拒时降 chemistry。被接受时写入一个 `custom_together` 事件，它的 `message_id` 是发出请求的那条用户消息，而她讲出来的事件的 `message_id` 是她自己的消息。用户的一起做的动作写下的每个事件同样如此，不论哪个种类；`dancing_together` 和 `naked_dancing_together` 的 `text` 是舞风的措辞（没有舞风的舞是 `null`）。用户的话从那条消息（`metadata.action.text`）里读，别处不存：事件视图以 `text` 带出（见下），开始它的那一回合，她的状态块和图的 `[此刻状态]` 把它写成 和对方一起：「{text}」。那条消息没了，`text` 为 `null`，标签读作 和对方一起做一件事。按事件的 `message_id` 取消息或取 image request 的客户端，要跳过每个 `message_id` 是用户消息的种类（见[事件](#post-v2compsessionsession_idevents)）。

**激情组。** 有 `sex_together`、`body_wash_together` 和 `hot_tub_together`；后两种不带字段，这一段其余部分讲 `sex_together`。它的字段全部可选。其中三个只进提示词和她的图，别处不用：`name`（或 `name_base64`）写做什么，`active` 写谁主动，`remain_clothing` 写双方各自还穿着什么。带 `name` 的 `sex_together` 被拒时降 bond 和 chemistry，不带的降 chemistry。engine 不自带任何名称；客户端每次请求时传它自己的，像 `{"type": "sex_together", "name": "姿势甲"}` 这样的例子里用的是占位。`name` 和 `name_base64` 同时出现、base64 解不开、解出来的字节不是 UTF-8、名称或自定义文字解码后不在 1–100 字符之内，都返回 `422`；`remain_clothing` 对象里出现未知的键也一样。`ignore_orientation: true` 让请求越过性向门槛（仍由判官决定），用于调试，不改变任何代价。`protection: false` 表示不戴套；不写或为 `true` 就是戴套，这个动作和以前完全一样。不戴套、而且前面的规则（性向门槛）没有拒掉它时，engine 在判官之前对她的 `risky` 和 `is_virgin` 掷一次，掷法和[她爱什么、不爱什么](life-events-needs.zh.md#她爱什么不爱什么)的那几个键一样：`risky: "love"` 三次里两次直接答应，`is_virgin: true` 或 `risky: "dislike"` 三次里两次直接拒绝，代价照被拒算，`love` 加 `is_virgin: true` 则不掷。其余情况，以及两个键都没有时，由判官决定，判官读到的那一行写明了是不戴套。这个请求会读[她的周期](life-events-needs.zh.md#她的周期)。经期里，戴套的三次里有两次在判官之前被拒，不付代价；不戴套的不会，goodwill 那一掷再加上用户高于 0 的 fame，并且只会接受。[她的排卵日](life-events-needs.zh.md#她的排卵日)里，戴不戴套都一样，goodwill 那一掷接受的机会是三倍，最多必定接受；请求被接受时，她的回复会读到两人这次想来得粗暴。响应和帧里都不写这些。不戴套而被接受时，在她有状态的部署里，它在自己那一回合抬高她的 `play`（见 [give 会改动需求](life-events-needs.zh.md#give-会改动需求)）。没写 `active` 时，`user_gender` 是男性、角色是女性则用户主动，`user_gender` 是女性、角色是男性则角色主动，其余情形用户主动。判官和回复读到的标记是 想和你上床，带名称时是 想和你上床：「{name}」；不戴套时是 想和你上床，不戴套 和 想和你上床，不戴套：「{name}」。1:1 聊天的图里，名称写进 `[此刻状态]` 的标签（和对方上床：「{name}」），`remain_clothing` 里她那一方写进她的 `[此刻穿着]`，另有一段 `[亲密]` 写谁主动、用户穿着什么；群聊和事件的图读作 什么都没穿 和不带名称的标签。`art_metadata.fear_cold` 为 `true` 的角色，什么都没穿 读作 身上只披着一件外套，里面什么都没穿（见下）；带 `remain_clothing: true` 时不另外披外套，她原来披着的那件留着（见上）。动作和其他动作一样存在用户行上，被接受时写下的 `having_sex_together` 事件以那条用户消息为 `message_id`，所以事件里之后的图读同一个名称。两个历史路由都把名称返回为 `name_base64`、自定义穿着返回为 `custom_base64`，从不返回纯文本，不管请求怎么发，`protection` 只在不戴套的那一行上以 `false` 返回；事件视图不带名称（`text` 为 `null`）。`protection` 不给图加任何段落：`[此刻穿着]` 和 `[亲密]` 与戴套时相同，合成器只在 `[最近场景]` 和 `[对方最新消息]` 引用用户那一行的地方读到这几个字。她的世界里有 `"no_contraception"` 时，engine 在存下动作之前清掉 `protection`，所以不管请求怎么写，`sex_together` 都按戴套收下、也按戴套返回（见[世界规则](life-events-needs.zh.md#世界规则)）。规则见 [life-events-needs.zh.md](life-events-needs.zh.md#激情组)。

**亲密的事件可以提前结束。** 除 `showering_together` 和 `bathing_together` 外的每个天然组种类（`free_diving_together`、`naked_horse_riding_together`、`naked_yoga_together`、`naked_hiking_together`、`naked_hot_spring_together`、`naked_dancing_together`、`naked_massaging_together`、`naked_catching_fish_together`）和每个激情组种类（`body_washing_together`、`hot_tub_together`、`having_sex_together`），不论是谁提的，在用户于事件开始之后做的某件事让 chemistry 档位下降时结束：被拒的动作、让 chemistry 跨过档位边界的[窗口](affinity-model.zh.md#窗口)收口、用户拒绝了她的请求，或被接受的分手（见下）。它的 `ends_at` 变成那一刻。不会讲出来，也不写消息；背景和她的周期继续。只由时间衰减造成的下降、让这个事件开出来的那一回合、写入来得晚的更早的回合、bond 的下降、chemistry 在第 1 档与第 −1 档之间的挪动、约会里的回合和约会的结算都不会结束它。按这些事件的 `ends_at` 排过任何东西的客户端，每个回合之后重读事件（[`GET …/effects`](#get-v2compsessionsession_ideffects)）。

**她在水里穿什么。** 开始天然组种类、`swimming_together`、`sunbathing_together`、`scuba_diving_together`、`surfing_together`、`windsurfing_together`、`hot_spring_together` 或 `sauna_together` 的那一回合，以及 `having_sex_together` 进行期间，engine 自己写 composer 的 `[此刻穿着]`，盖过指定的 `outfit`：天然组种类和性写 什么都没穿（性的 1:1 聊天图改写动作里她的穿着）；游泳、晒日光浴和泡温泉时写一件泳装，看角色的 `art_metadata.gender`、这一对是否性向相容、她是否处女和 chemistry 档位，chemistry 到 0.95 起什么都没穿；蒸桑拿时按这一对是否性向相容和 chemistry 档位走一道阶梯，从浴袍（身上只穿着一件浴袍）到浴巾、松松地裹着的浴巾，性向相容的一对到第 5 档什么都没穿；角色性别既不是 `female` 也不是 `male` 时泡温泉裹一条浴巾，性向相容的一对写 身上只松松地裹着一条浴巾，否则写 身上只裹着一条浴巾。性向不相容的一对到 chemistry 第 5 档时，照第 3 档的相容一对来穿（见 [chemistry 到第 5 档的一对](life-events-needs.zh.md#chemistry-到第-5-档的一对)）。表见 [life-events-needs.zh.md](life-events-needs.zh.md#她在水里穿什么)。这一对按请求自己的 scope 读：这一轮的 `affinity_scope`、群聊发言人的 `member_scopes`、事件请求的 `affinity_scope`。被接受的这一轮自己的图算，约会里画的图也算（那里这个种类只是这一回合她的状态）。1:1 聊天回合里她回复的穿着一行写的也是这一身。开始那一回合的图把这一行存为她的穿着，从下一张图起，她穿的就是它，或者服装管家、用户给她换上的那一身（见[这一行会存下](life-events-needs.zh.md#这一行会存下)）。她的衣柜不动，别的种类也不适用，被用户的 `fkk` 脱了的事件，以及她自己的 `doing_makeup` 或 `changing_clothes` 除外：这两种不论哪一对都把她的穿着解开一半，只是 `art_metadata.decorum` 为 `love` 的角色化妆时照常穿着（见上、[化妆与换衣服](life-events-needs.zh.md#化妆与换衣服)，以及[合成器](model-config.zh.md#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)）。`art_metadata.fear_cold` 为 `true` 的角色，在陆地上的一起做的事里被 engine 写成光着身子时（晒日光浴和蒸桑拿除外）留着一件外套：这一行读作 身上只披着一件外套，里面什么都没穿，仍然算光着，出现在她的回复、图的 `[此刻穿着]` 和图的审计 `inputs.clothing` 里，直到被接受的 `ask_strip` 或 `strip` 让她脱掉它（见[那件外套](life-events-needs.zh.md#那件外套)）。她先换了衣服时，一起游泳、晒日光浴、水肺潜水、冲浪、玩帆板、泡温泉或蒸桑拿改穿她换上的那一身：泳衣或浴巾七种都穿着，浴袍和日式浴衣在泡温泉和蒸桑拿时穿着。engine 从写入这个事件的那条用户消息之前 45 分钟内她最新的那张图里读它，冷却期里被接受的 `ask_wear` 和平时一样给她换衣服（见[她先换了衣服](life-events-needs.zh.md#她先换了衣服)）。在 `unclothed` 里这些行都不写：她在每张图、每条回复里都是 什么都没穿，不披外套（见[没有衣服的世界](life-events-needs.zh.md#没有衣服的世界)）。

**上床与求婚。** `sex_together`、`fall_asleep_together` 和 `propose` 是请她上床、一起躺下睡觉、向她求婚：她自己提出的 `sleep_together`、`fall_asleep_together` 和 `propose`（见[生活选择](#post-v2compsessionsession_idlife-choiceschoice_id)）由用户反过来提。她在一个 session 或它的约会里答应过用户的 `sex_together` 之后，在这个 session 里不会再自己提出 `sleep_together`，答应过用户的 `fall_asleep_together` 之后不会再自己提出 `fall_asleep_together`；被拒的不算，她已经提出、还在等回答的请求保持原样。这一对在水里或在床上时（`swimming_together`、`scuba_diving_together`、`surfing_together`、`windsurfing_together`、`hot_spring_together`、`showering_together`、`bathing_together`、`body_washing_together`、`hot_tub_together`、`free_diving_together` 或 `naked_hot_spring_together` 的冷却期正在进行，或 `having_sex_together` 正在进行），她不提 `sleep_together`：什么都不记为已定，冷却也不开始，事件结束后的下一个被判官评过的回合可以提。她自己的 `bathe_together` 只在一起上床之后提出：被接受的 `sex_together`，或用户答应她的 `sleep_together`，写下的 `having_sex_together`（见[生活选择](#post-v2compsessionsession_idlife-choiceschoice_id)）。约会之外被接受的 `sex_together` 写入 `having_sex_together`，在抽取看来结束她的处女身份（见[事件](#post-v2compsessionsession_idevents)）。这几种用户都可以再提，每次都由判官决定。

**关系状态。** `propose` 和 `break_up` 挪动这一对的[关系状态](affinity-model.zh.md#关系状态)。两者都不是一起做的动作：不写事件，本身也不是出图回合，被拒时哪条线都不降。在判官之前，状态不是 `dating`、`fwb` 或 `situationship` 时 `propose` 被拒，状态不可分手（可分手的是 `dating`、`partner`、`fwb`、`situationship`、`engaged`）时 `break_up` 被拒：不问判官，有没有 LLM 判官，回应都是 `refuse`，什么都不变。其余由判官决定。`propose` 被接受，这一对变为 `engaged`。`break_up` 的回应表示她同不同意分手，即 同意分手 或 不同意分手：接受时这一对变为 `ex`，冷战结束，chemistry 线落进第 −1 档（chemistry 分数在 `0` 及以上时，它的两个轴都设为 `−0.075`；已经在 `0` 以下的保持原样，bond 不动；见[分手的代价](affinity-model.zh.md#分手的代价)）；拒绝时状态不变，没有冷战就开始冷战。状态在保存回答时挪动，落在这个 session 上，约会里落在发出邀约的那个 session 上，之后各个快照路由都会报告它。BYOC 实例上什么状态都不挪动：`propose` 在任何状态下都交给判官、什么都不挪动，`break_up` 一律被拒。

**让你拍照。** 请求带 `image`、部署配置了 `[tasks.chat_image_prompt_compose]` 时，被接受的 `photo` 以 `reply_text_image` 回复：先是她的话，再是一条以她的脸部参考为基础、按当前场景组出来的 `image_request`。有没有 LLM 判官都一样。被接受的 `strip` 或 `ask_strip` 也这样回复，被接受的 `ask_dancing`（用户想看她跳支舞，图是她在跳舞）、被接受的 `ask_wear`（图是她换上那一身的样子）和任何被接受的一起做的动作也一样。被拒的 `photo`、`strip`、`ask_strip`、`ask_dancing`、`ask_wear` 或一起做的动作，或没有这项出图能力的，只回文字。被接受而只缺 `image` 块的，回复带 [`image_withheld`](#a-withheld-picture)。`image.force = true` 仍让这一轮是 `reply_image`，被拒时图按拒绝的结果来画。

**情绪化回复。** 部署打开 [`tones.emotional`](model-config.zh.md#tones--聊天语气仅限-chat-任务)（大于 0）时，带 `french_kiss`、`tease`、`hug_from_behind`、`touch`、`strip`、`ask_strip`、天然组或激情组的一起做的动作（`shower_together`、`bath_together`、`body_wash_together`、`hot_tub_together`、`free_dive_together`、`ride_horse_naked_together`、`yoga_naked_together`、`hike_naked_together`、`hot_spring_naked_together`、`dance_naked_together`、`massage_naked_together`、`catch_fish_naked_together`、`sex_together`）、`underwear`、`towel`、`leaves`、`leaf`、`foam`、`naked_apron`、`lingerie` 或 `sexy_pajamas` 的 `ask_wear`、`propose`、`break_up`、`threaten` 或 `tip` 的回合用 `emotional` 语气回复，接受、拒绝都一样：回复只凭人设、这个动作和她的决定来写，不看聊天历史、`[user_profile]` 和亲密度结论。接受还是拒绝仍照上面的方式决定。回复的行带 `metadata.tone = "emotional"`。不带动作的回合可能抽一次语气（见[语气](model-config.zh.md#tones--聊天语气仅限-chat-任务)）；只有抽过签时，它的 assistant 行才带 `metadata.tone`（`"mean"`、`"drowsy"`、`"erotic"`、`"emotional"`、`"focused"` 或 `"default"`）。

**erotic 回复。** 部署打开 [`tones.erotic`](model-config.zh.md#tones--聊天语气仅限-chat-任务)（大于 0）时，她接受 `sex_together`、`body_wash_together` 或 `hot_tub_together` 的那条回复可能改用 `erotic` 语气：在 `emotional` 回复之上，再告诉她用户是她的什么人。她接受激情动作（`french_kiss`、`tease`、`lick`、`touch`、`ask_massage`）的那条回复、用户接受她提的 `sleep_together`、`bathe_together`、`body_wash_together` 或 `hot_tub_together` 时她的那条回复、`sudden_desire` 开始时发的那条消息（代替它的请求除外）、以及 `sex_addict` 为 `true` 的角色的日常回合也可能如此。这一对要在那条消息的 `affinity_scope` 上是性向相容的，所以回答她的邀请时，请求应带上和聊天回合相同的 scope。这类消息的行带 `metadata.tone = "erotic"`。

**mean 与 drowsy 回复。** 不带动作的回合还有两种语气。部署打开 [`tones.mean`](model-config.zh.md#tones--聊天语气仅限-chat-任务)（大于 0）、
这一对又在[冷战](affinity-model.zh.md#冷战)中时，她的回复可能用 `mean` 语气：照默认回复来写，但压得很短，话里带刺。
不在冷战中时，她的 `irritability` 为 `high`，并且她对用户的耐心本来就低（`patience` 在 `affinity_scope` 里且低于 0.35）或角色卡的 `art_metadata.moody` 为 `true`，也掷同一次。
部署打开 `tones.drowsy` 时，`asleep_together` 或 `having_sex_together` 事件结束后她的第一条文字回复可能用 `drowsy` 语气：
她刚在用户身边睡醒，回复时面前没有聊天历史。这些行带 `metadata.tone = "mean"` 或 `"drowsy"`。

**她睡着时发来的消息。** 角色卡的 `art_metadata.timezone` 是合法 IANA 时区的角色，每天按这只钟睡六个小时，[`GET …/effects`](#get-v2compsessionsession_ideffects) 的 `sleep` 说明她此刻是否睡着。
她睡着时发来的 1:1 文字消息会把她叫醒，这一回合和别的回合一样走：她会回复。判官不知道这件事，所以她的睡眠不会多出一条让回合沉默的路。
她写回复时知道是这条消息把她弄醒的（现在是你睡觉的时间，你是被这条消息弄醒的：带着睡意），在她睡觉的那几个小时里跟在它后面、每条与前一条相隔不到 30 分钟的消息，回复时也一样。
配置了 LLM 判官时，一晚里第一次被叫醒会让她的 `irritability` 升高。这不是 `drowsy` 语气，被叫醒这件事本身也不依赖判官。群聊回合、语音回合和 `/open` 不会叫醒她，也不带这一行。

**约会。** `date` 是约她出去。先过 engine 的门槛：`short` 没有门槛，`mid` 要求 bond 达到第 2 档，她离线、正在另一场约会里，或有背景在进行而前景是 `temp_work`（见[中景](life-events-needs.zh.md#中景)）时一律不通过；
门槛不通过就是拒绝，不问判官。被拒时这一回合是没有代价的普通回合。被接受时，这一回合的 `final` 帧带 `activity`：
`id`、`sub_session_id`、`duration`、`place`、`content`、`status`、`started_at` 和 `ends_at`。约会从她那条回复起，在这个子会话里持续
`duration` 那么久，期间她的 1:1 文字会话暂停；约会的回合发到 `sub_session_id`，到点或经[结束路由](#post-v2compsessionsession_idactivitiesactivity_idend)结束。
邀约这一回合只有文字：不出图，`image.force` 被忽略。整套机制见 [activities.zh.md](activities.zh.md)。

带动作时 `content` 可以为空，也可以和 `image_url`、`image` 同时出现。取值不合规（超出范围、缺少 `item`/`text`/`amount_usd`/`kind`/`name`/`duration`/`place`/`content`/`accessory`，以及按上文不合规的 `sex_together` 名称或自定义穿着）一律返回 `422`，`code: "unprocessable"`；`type`、`item`、`accessory` 或 `duration` 不在上表取值内时，请求体按无法解析的 JSON 拒绝（同样是 `422`）。动作存在用户行上，两套历史接口都以 `action` 字段返回，该回合生效之后带 `response`；`sex_together` 的名称和自定义穿着只以 `name_base64` 和 `custom_base64` 返回。

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "来，陪我喝点",
        "client_msg_id": "01J4444444444444444444444A",
        "action": {"type": "give", "item": "alcohol", "name": "威士忌", "quantity": 2}
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

打赏不会以数字形式进入任何模型：判官和回复看到的是这笔钱相当于什么（从一杯饮料到一个国家，共七档）以及它在角色心里算多大一笔。engine 只记录 `amount_usd`，不核实付款；被拒的打赏怎么处理那笔钱，由调用方决定。

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "",
        "client_msg_id": "01J3333333333333333333333A",
        "action": {"type": "tip", "amount_usd": 9.99}
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

被接受的 `gift` 会进入角色的持有物品（`kind: "item"`）或衣柜（`kind: "clothing"`），
从下一轮起她就知道自己有这件东西；被拒的什么也不进。`art_metadata.setting` 为 `"unclothed"`（或含它的数组）的角色，
`kind: "clothing"` 的 `gift` 在判官运行之前就被拒，不降档。与打赏一样，engine 信任这个字段：
如果调用方把礼物做成付费商品，就要拦下 client 直接发来的 `gift`，被拒时自行结算。

**可选：outfit。** `outfit` 指定角色这一轮穿什么，通常取自她的衣柜（见下方 items
路由），engine 不检查它在不在衣柜里。trim 后 1–64 字，不能含换行或控制字符（否则
`422`）；空白视为没带。带了 outfit，本轮回复和本轮的图都穿这件。不带时，
开启了[服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)就由它给图里的她定穿着，
她的回复穿的是她存下的穿着，前提是它在最近 45 分钟内存下、由服装管家定。没开服装管家时，
除了上文引擎自己写的那几种情况，没有谁给她定穿着，图就在没有穿着的情况下合成。不论开不开服装管家，
自己没有穿着的回复，在她存下的穿着是为被接受的 `ask_wear` 换上的那一身时，也会穿上它（见上文）。
`ask_wear` 或 `ask_wear_accessory` 和非空白的 `outfit` 一起发，返回 `422`。`art_metadata.setting` 为 `"unclothed"`（或含它的数组）的角色，
不管 `outfit` 写什么都是 什么都没穿（见[没有衣服的世界](life-events-needs.zh.md#没有衣服的世界)）。

**可选：图片输入（vision）。** 请求体可附加 `image_url` —— 绝对 `http(s)`
URL，需带 host、不含空白、≤ 2048 字符。带图时引擎先跑一段 vision *describe*
预处理（`chat_vision` 任务），把图片描述喂给回复。URL 非法时作为 pre-stream 错误返回
`422 Unprocessable Entity`（`code: "unprocessable"`）。仅当
`[tasks.chat_vision]` 配了非空 `filter_prompt` 时 vision 才生效（见
[model-config.zh.md](model-config.zh.md)）。

被选中回答的模型列在 `[tasks.chat_companion].vision_models` 里时，图片直接发给
回话模型，describe 改在回复之后跑，留给后面的轮次用
（[model-config.zh.md](model-config.zh.md#由回话模型自己看图)）。这时用户行带
`metadata.image_seen: true`，describe 落库后再带 `metadata.vision`。引擎自己不
取图、也不存图：这个 URL 要一直能被模型供应商读到，直到回复和 describe 都跑完，
也就是这一轮之后的几秒。

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "这张图里有什么？",
        "client_msg_id": "01J3333333333333333333333A",
        "image_url": "https://example.com/cat.jpg"
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

**可选：伴侣图片回复。** 请求体可附加 `image` 对象（`ImageReplyParams`），请求或强制本轮生成一张伴侣发送的图片。这个块决定的是图交不交付，不是判不判图：发送 `image: {}` 用引擎内置默认值要图；**省略它，这一轮要么只回文字，要么不回**。调用方自己的 per-turn 策略（额度、价格）留在调用方。

<a id="a-withheld-picture"></a>
**没有交付的图。** 这一轮判了发图，或者她接受了一个会带图的动作，而请求没有 `image` 块，这一轮就是普通的 `reply`：不组提示词，不发 `image_request`，也不告诉回复后面有图。这条回复的每个 `meta` 帧带 `image_withheld: true`，两个 history 路由里它的行也带，异步轮次、重放和重新加载都从那里读到。其他地方整个键省略，也不会和 `image: true` 同时出现。

| 客户端想要 | 做法 |
|---|---|
| 提示词，现在画或先存着 | 发 `image`，读 `image_request` |
| 不要提示词，但想知道本来有没有图 | 不发 `image`，读 `image_withheld` |
| 都不要 | 不发 `image`，忽略这个标记 |

部署配了 `[tasks.chat_image_prompt_compose]` 和判官 prompt 时，不管带不带这个块，每个普通回合都要问判官要不要附图，回复要等这次调用。

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -H "Accept: text/event-stream" \
  -d '{
        "content": "给我看个笑脸",
        "client_msg_id": "01J3333333333333333333333A",
        "image": {
          "force": true,
          "style": "realistic",
          "aspect_ratio": "3:4"
        }
      }' \
  http://localhost:8080/comp/chat/<session_id>/message/stream
```

出现 `image` 块表示消费方负责本轮的画图动作；引擎只组装提示词并发送单个
`image_request` 帧（绝不在聊天流上绘图）。有事件在进行时，合成器会被告知她此刻在做什么，
所以图和她的状态一致（见 [model-config.zh.md](model-config.zh.md#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)）。

`ImageReplyParams` 字段（全部可选）：

| 字段 | 类型 | 默认值 | 备注 |
|---|---|---|---|
| `force` | `bool` | `false` | 强制本轮发图，跳过决策——该轮固定为 `reply_image`（仅图片，无文字回复），角色离线期间也一样。要求部署配置了 `[tasks.chat_image_prompt_compose]`（否则 `422`），且 `content` 遵循普通的非空规则。`false` 时由判官决定普通回合要不要附图；没有判官就不附。1.0.1 之前旧契约遗留的 `mode` 键可以正常反序列化，但会被静默忽略。 |
| `style` | `"realistic"` \| `"semi_realistic"` \| `"anime"` | `"realistic"` | 引擎内置三种风格预设之一；`"realistic"` 是引擎内置默认值。 |
| `style_text` | `String` | 无 | 用户自己的话写的画风，最多 300 字，代替 `style` 点名的预设（见下）。 |
| `aspect_ratio` | `String` | 无 | 允许值：`1:1`、`3:4`、`4:3`、`9:16`、`16:9`；省略时不存在（判官的回答 → 请求 → 不存在）。非法时返回 `422`。 |
| `prompt_variant` | `String` | 无 | 选择 `[tasks.chat_image_prompt_compose].filter_prompt` 的一个变体：按下标（`"0"`、`"1"`）或按 key（`"a"`、`"b"`），取决于该任务的配置形态（见 [model-config.zh.md](model-config.zh.md)）。`"raw"` 不带任何特殊含义：只有当该部署把某个变体配置在这个字面量 key 下时才会命中，和其他任意变体名一样。下标/key 没命中——包括未配置的 `"raw"`——都会回退到引擎内置的合成器提示词，绝不报 `422` 或其他错误。该任务未配置，或配置为单一纯字符串提示词时，此字段被忽略。 |

**用户自己的话写的画风（`style_text`）。** 其中的空白（换行也算）都折成一个空格，再去掉首尾；折完是空的等于不带，折完超过 300 字返回 `422`。
合成器把它当作画风来读，写进自己组装的提示词里，不再加任何预设的那句话，所以这段文字本身从不到达画图模型。
合成器没有产出、引擎退回到自己的提示词时，这段文字不起作用，用 `style` 里的预设：两个都带上。不带时，图照 `style` 说的来合成。
合成器那一侧见 [model-config.zh.md](model-config.zh.md#用户自己写的画风)。

**参考图选择（`image_ref`）。** 判官的回答带有 `image_ref`（`"face"` \| `"previous"`，默认 `"face"`），并附带在下方的 `image_request` 帧中——聊天流本身不会把它解析成实际 URL。`previous` 且无可用图时回退到 `face` 的规则，以及 `face_ref_url` / `prev_image_url` 参考图 URL，都属于消费方自己调用的图像供应商（引擎没有绘图端点）。持久化的 `metadata.image` 标记记录合成器决定的图片主题、画幅，以及它的 `caption`（合成器随 prompt 一起返回的一句话描述；没有则为 `None`——聊天历史和 judge transcript 只读回 caption，从不读回那段长 prompt；合成器自己的 `[最近场景]` 把之前的图写成 `（发送了一张图片）`，不带 caption），加上——仅当合成器 LLM 调用成功时——审计三元组 `compose_variant`（命中的 `filter_prompt` key/下标，纯字符串或内置提示词时缺省）、`compose_model` 和 `compose_generation_id`。三元组缺失意味着本轮没有成功合成（fail-open 降级，或合成器未配置）。只要审计写入本身成功，就会带一个 `compose_event_id` 指针——不管合成本身有没有成功——它是通往 `engine.chat_images_events` 的可达链接，拼装出的**线上 wire** prompt 实际存在那张表里（`metadata.image` 标记从不重复存它）；详见 [LLM audit → 图片链路事件表](llm-audit.zh.md#图片链路事件表)。标记同时记录 `image_ref`（`"face"` \| `"previous"`），让完整的 `image_request` 载荷事后仍可取回（该键加入之前落库的旧行没有）。

校验：`force` 而部署未配置
`[tasks.chat_image_prompt_compose]` → `422`（合成器是唯一的提示词来源；没有它，
强制出图只能产出一张无视用户消息的通用肖像）。`aspect_ratio` 不在允许集时，作为
pre-stream 错误返回 `422 Unprocessable Entity`（`code: "unprocessable"`）。以上
全部是 pre-stream 错误：不会落任何用户行。

**`image_request` SSE 帧** — 每个图片轮次发出一次，取代任何引擎内绘图。引擎负责组装提示词；由消费方通过自己的图像供应商绘制（引擎没有绘图端点）。聊天流本身不绘图、不回传图像字节、不持久化绘图结果。

```
data: {"type":"image_request","message_id":"01J...","composed_prompt":"5YaZ5a6e...","image_ref":"face","aspect_ratio":"3:4"}
```

| 字段 | 类型 | 说明 |
|------|------|------|
| `type` | `"image_request"` | 帧类型标识。|
| `message_id` | `String` | 真实的 assistant `message_id`；绘图与存储都以它为键。|
| `composed_prompt` | `String` | 最终发给图像服务的提示词的 UTF-8 字节的 base64（`STANDARD`，无换行）。在最后一跳解码后原样用作图像服务的文本提示词，不要再重建任何提示词逻辑。|
| `image_ref` | `"face"` \| `"previous"` | 计划选择的参考图；实际 URL 由消费方解析。|
| `aspect_ratio` | `String` \| 不存在 | 语义画幅（`1:1`,`3:4`,`4:3`,`9:16`,`16:9`）或不存在。画幅→分辨率映射由消费方负责，引擎不发送宽高。|
| `companion` | `{member_session_id, instance_id}` \| 不存在 | [群聊](group-chat.zh.md#导演)图片轮里导演安排了同框成员时才有：再取那位角色的脸参考图，两人一起画。1:1 轮次、只有一个人的群聊图，以及合成器退回单人肖像时都没有。|

**完整 SSE 帧序列：**

- 纯图片：`meta(reply_image) → done → image_request → final`
- 图文：`meta(reply_text_image) → delta* → done → image_request → final`
- `ghost`：`meta(action_type=ghost) → done → final` — 无 `delta`，`meta` 中无 `model`，`done` 的 `usage` 和 `generation_id` 均为 `null`。该轮伴侣保持沉默，未调用聊天模型。
- 带推理的回合：问了判官、判官又返回了推理时，`reasoning*` 排在这份列表里每种形状的最前面，在 `action_response` 和 `body_state` 之前：`reasoning* → meta(reply) → delta* → done → final`
- 动作轮次：形状相同，只是 `action_response` 排在第一个 `meta` 之前——`action_response → meta(reply) → delta* → done → final`；不会是 `ghost`
- 有出图能力时被接受的 `photo`、`strip`、`ask_strip`、`ask_dancing`、`ask_wear`、`ask_wear_accessory` 或一起做的动作：`action_response → meta(reply_text_image) → delta* → done → image_request → final`
- 被接受的 `date`：`action_response → meta(reply) → delta* → done → final`，`final` 上带 `activity`
- 带余效的回合，以及配了判官 prompt 的部署上每个越过离线 ghost 和 goodwill ghost 的 1:1 回合：`body_state` 位于第一个 `meta` 之前，两者都发时排在 `action_response` 之后——例如 `action_response → body_state → meta(reply) → delta* → done → final`
- `product_qa`：`meta(action_type=product_qa) → delta* → done → final` — 只在重放 v3.4 之前的产品问答时出现，形状与普通文本回复相同。

引擎从不绘图，也不存在任何绘图生命周期帧：消费方收到 `image_request` 后自行调用图像供应商。

这个帧本身只在线上（wire-only）。发帧时不在场的消费方——异步轮次，或中途断线的
stream 客户端——事后可通过
[`GET /comp/chat/{session_id}/messages/{message_id}/image-request`](#get-compchatsession_idmessagesmessage_idimage-request)
取回同一份载荷；历史里的图片轮以 assistant 行上的 `metadata.image` 为识别标志。

**可选：自带密钥。** 请求体可附加 `byok`——终端用户自己的兼容 OpenAI 的端点、模型选择、fallback 链、
`retry_depth`、`output_regex` 和 `fallback_to_platform`——使本轮回复在终端用户自己的账户上运行。
只有请求同时带有与部署的 `BYOK_CALLER_SECRET` 相符的 `X-Byok-Caller-Secret` 时，引擎才会采纳；
否则返回 `403 byok_forbidden`。无效的块返回 `400 invalid_payload`。两者都在写入任何行之前拒绝。
见 [byok.zh.md](byok.zh.md)。

**可选：自带角色。** 请求体可附加 `character`——用实例的 key 封装的角色卡。会话的实例是 BYOC 实例时
必填，在其他实例上则拒绝（`400 invalid_payload`）。只有请求同时带有与部署的 `BYOC_CALLER_SECRET`
相符的 `X-Byoc-Caller-Secret` 时，引擎才会采纳；否则返回 `403 byoc_forbidden`。无法在实例的 key
下打开的卡片返回 `403 byoc_card_rejected`；格式错误或不是合法卡片的返回 `400 invalid_payload`。
这些都在写入任何行之前拒绝。它可以与 `byok` 叠加：卡片提供角色，`byok` 块提供回复模型。
见 [byoc.zh.md](byoc.zh.md) 和 [BYOC](#自带角色byoc)。

### `POST /v2/comp/session/{session_id}/message/async`

只入队的对话轮——上面流式端点的异步替代方案，给无法保持 SSE 连接的调用方用（bot
网关、后台发送器）。请求体、字段校验与鉴权/归属/`wrong_channel` 检查都与
`message/stream` 相同（两边的 `client_msg_id` 都是必填），且这里永远不返回回复内容：后台 worker
跑同一条生成管线，回复落在 `engine.chat_messages`，从历史接口或 Supabase
Realtime 读取。队列行（`chat_turn_queue.params`）按原样存下请求，动作也在内，所以排队的或被复活的回合照请求跑；
任何路由都不读回它，它随所属的消息一起删除。

改名前的路径 `POST /v2/comp/chat/{session_id}/message/async` 已在 1.6.0 移除，现在返回 404（带有效 bearer 时；`require_auth`
仍先于路由匹配返回 401）——见 [`docs/migrating/v1-6-0-async-chat.md`](migrating/v1-6-0-async-chat.md)。

```bash
curl -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -d '{"content":"hi","client_msg_id":"01J3333333333333333333333A"}' \
  http://localhost:8080/v2/comp/session/<session_id>/message/async
```

| 情形 | 响应 |
|---|---|
| 新消息入队 | `202 {"status":"queued","user_message_id":...}` |
| 重投一个仍在 pending/claimed 的 `client_msg_id` | `202 {"status":"already_queued",...}` |
| 重投一个已处理的 `client_msg_id` | `200 {"status":"already_completed",...}` |
| 重投一个终态失败的 `client_msg_id` | `200 {"status":"failed",...}`——换个新 `client_msg_id` 重试 |
| 单会话待处理深度超过 `CHAT_QUEUE_PENDING_CAP` | `429 rate_limited` |
| 请求体带 `byok` | `400 invalid_payload`——BYOK 仅支持 stream |
| 请求体带 `character` | `400 invalid_payload`——BYOC 仅支持 stream |
| 会话属于 BYOC 实例 | `400 byoc_unsupported`——它的轮次会在从不持有卡片的 worker 里运行 |
| 其余流前失败 | 与 `message/stream` 相同的 `StreamPreError` 形状与错误码 |

一个会话同一时刻只跑一轮，最新的待处理消息最先处理。

**连发只回一次。** 第一条消息立即开始生成。生成期间到达的普通文字消息先等着，然后合成一轮处理：只有一条回复，挂在其中最新的那条消息上，写的时候看得到全部几条。

- 带 `action`、`image_url`、`reply_to_message_id` 或 `outfit`，或者用 `image.force: true` 指定要图的消息单独回答，不参与合并。只写了画风或宽高比的 `image` 不算。这样的消息也会截断合并：在它之前发的另成一轮。
- 这一轮使用最新那条消息的参数（`tier`、各个 scope、`prompt_traits`、locale）。
- 在模型眼里，连发是一条用户消息，各行用换行连接。落库时每一条仍是自己的一行，历史、记忆和导出里都是如此。
- 好感度只动一次；她按了表情的话，按在最新那条消息上。
- 这一轮最终失败时只留一条 `system_error` 通知，挂在最新那条消息上。
- 重投一条已被合并的消息的 `client_msg_id`，得到的是它并入的那一轮的状态。
- 被合并的消息在所属的那一轮结束前仍计入 `CHAT_QUEUE_PENDING_CAP`。

历史里每条用户行的 [`turn`](#get-compchatsession_idhistorylimit20offset0) 说明她是否还在写，以及回复挂在哪条消息上。

Worker 配置（`CHAT_QUEUE_*` 环境变量）见
[部署 → 運維注意事項](deploying.zh.md#運維注意事項)。设计文档：
[异步对话端点](superpowers/specs/2026-08-20-async-chat-endpoint-design.md)、
[连发合并](superpowers/specs/2026-12-27-async-burst-merge-design.md)。

### `POST /v2/comp/session/{session_id}/message/{message_id}/image/edit`

改一张角色已经发过的图。`{message_id}` 指向一个图片回合 —— 历史里带
`"image": true` 的那条消息。引擎用这张图的画面主体加上这条指令合成新的图片
提示词，落一条新的纯图片 assistant 消息，并返回它的 `image_request` 载荷；
消费方照常画，与聊天里的图片回合一致。

```json
{
  "instruction": "换套衣服",
  "style": "realistic",
  "aspect_ratio": "3:4",
  "prompt_variant": "a",
  "persist_instruction": true,
  "evaluate_affinity": true,
  "reply_with_text": 0.4,
  "tier": "gold",
  "prompt_traits": [{ "tag": "allow_nsfw", "text": "…" }]
}
```

- `instruction` —— 必填，非空白，≤4096 字。要改什么，用用户自己的话写。
  不带 `persist_instruction` 时它是画图的输入，不是一条聊天消息：
  只记在审计行上，不落成对话。
- `style` —— `realistic`（缺省）| `semi_realistic` | `anime`。传原图用的风格；
  引擎不会把风格记在消息上。
- `style_text` —— 用户自己的话写的画风，代替预设，规则同聊天回合的 [`style_text`](#post-compchatsession_idmessagestream)。
  改图没有兜底提示词：合成器没有产出时，改图和不带这段文字时一样失败。
- `aspect_ratio` —— `1:1` | `3:4` | `4:3` | `9:16` | `16:9`。缺省沿用原图回合的。
- `prompt_variant` —— 选 `[tasks.chat_image_edit_compose].filter_prompt` 的变体，
  规则与聊天路径的 `image.prompt_variant` 相同。
- `persist_instruction` —— 缺省 `false`。设上时，指令落成一条普通的
  `role='user'` 消息，引用原图回合（`metadata.reply_to_message_id`，
  与聊天路径写的是同一个键），新图片行挂在它上面，不再沿用原图的回合。
  历史自然回放整轮：用户指令 → 角色新图。这条 user row 是真实的用户消息 ——
  和用户说的其他话一样，进 companion context、记忆抽取和之后的好感度评估。它带
  `metadata.image_edit = true`，[观念抽取](insights.zh.md#抽取哪些行)会跳过它。
- `evaluate_affinity` —— 缺省 `false`。设上时，这一轮走标准的逐轮好感度判官：
  用户说的是这条指令，角色答的是新图的 caption。判官是脱管跑的 —— 响应不等它。
  与 `persist_instruction` 正交（判官读的都是指令本身）；落了指令行时，
  好感度事件的 `user_message_id` 锚到那条指令消息，这一轮也和打字的消息一样计入两条线的[窗口](affinity-model.zh.md#窗口)；
  没有落指令行时，判官只读 `warmth`、`patience` 的档，两条线都不动。会被 `reply_with_text`
  覆盖 —— 它启动的完整管线本来就带判官。
- `reply_with_text` —— 缺省不带；取值 `0.0`–`1.0`，越界 422。需要
  `persist_instruction`（没带时静默不起作用）。带上时这次编辑就是一个
  **完整聊天回合**：事后整条 post-turn 管线照跑 —— 好感度、记忆、观念抽取，
  和聊天回合一模一样 —— 而这个值是角色随图说话的概率。`0` 永不
  （每次 `reply_image`）、`1` 必说（每次 `reply_text_image`），中间由引擎掷骰
  —— 骰子在这里顶替 PDE，本端点从不请判官定 action。文本半边是一次真实的
  companion 模型回复，由落库的指令行驱动（带历史、记忆召回与关系上下文），
  和图片落在同一条 assistant 行里，与聊天路径同形，落库前过一遍与聊天回复相同的
  `output_regex`（见 [model-config.zh.md](model-config.zh.md)）。文本调用失败或回了空文本
  就降级成 `reply_image` —— 图才是这一轮的主体 —— 失败证据留在该行的
  失败列里。文本半边没有穿着一行，这次编辑既不问[服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)，
  也不改变之后各轮回复带入的穿着，因为改好的图不存穿着。文本半边也没有所在地点那一行：
  这次编辑既不问[场景主管](model-config.zh.md#taskspde_scene--场景主管opt-in)，也不问场景秘书。
- `tier` / `prompt_traits` —— 给文本半边用，语义与聊天路径完全一致：`tier` 选
  `[tasks.chat_companion.tiers.<tier>]` 的模型和 `allow_traits`，`prompt_traits`
  过了这层门才注入（见 [prompt-traits.zh.md](prompt-traits.zh.md)）。
  `prompt_traits` 每次调用都校验（格式不对 400）；两者只在 `reply_with_text`
  掷出文本半边时起作用。assistant 行的 `metadata.prompt_traits` / `metadata.tier`
  留的审计副本与聊天回合相同。
- `user_timezone`、`user_country`、`user_region` — 与聊天请求体相同的用户所在地（见 stream 端点）。
  只有掷出文字回复时才会读，并记在那一行的 metadata 里。
- `character` —— 封装好的角色卡，用于实例是 BYOC 实例的会话：那里必填，其他实例上拒绝。
  需要 `X-Byoc-Caller-Secret`。图片依据卡片的 `appearance` 修改。见 [byoc.zh.md](byoc.zh.md)。

```json
{
  "message_id": "…",
  "edit_of": "…",
  "composed_prompt": "<base64>",
  "image_ref": "previous",
  "aspect_ratio": "3:4",
  "caption": "换了条裙子",
  "instruction_message_id": "…",
  "action_type": "reply_text_image",
  "reply_text": "新造型来啦，你看看喜欢吗"
}
```

`instruction_message_id` 只在设了 `persist_instruction` 时出现：
落库的那条指令消息，客户端不用重拉历史就能渲染用户气泡。

`action_type` 报这一轮是什么：`reply_with_text` 的骰子掷中且文本落地时是
`reply_text_image`，其余一律 `reply_image` —— 包括所有没带 `reply_with_text`
的调用。`reply_text` 恰好只在 `reply_text_image` 回合出现。

`composed_prompt` 是 UTF-8 提示词的 base64（STANDARD）—— 与 SSE `image_request`
帧、恢复端点的编码一致，现成的画图链路可直接消费。`image_ref` 恒为 `previous`，
在编辑回合里它指的是 **`edit_of` 那张图**，不是消费方最后画的那张。

新消息就是一个普通的图片回合：历史里带 `"image": true`，提示词可经
`GET /comp/chat/{session_id}/messages/{message_id}/image-request` 恢复。它的
`metadata.image` 另外带一个 `edit_of`。编辑出来的图还可以再编辑。

这次调用里回合的其余部分默认一概不跑：不做 PDE 判定、不动好感度、不抽观念
与记忆。两个可选项往外放：`evaluate_affinity` 只跑好感度这一段，别的照旧不跑；
`reply_with_text` 则把整次调用变成一个完整聊天回合（见上）。
不带 `persist_instruction` 时新行沿用原图行的 `user_message_id` ——
这次编辑属于原图所回应的那个回合；带上时，新行的 `user_message_id`
就是落库的那条指令消息。生活事件的图（`POST …/events`）不回应任何用户消息，
所以编辑它必须带 `persist_instruction: true`，不带就返回 `409`。

在[约会](activities.zh.md)的子会话上、约会进行期间，改图在约会的父会话上读写这段关系；`evaluate_affinity` 或 `reply_with_text`
的好感度那一步把这一回合记为不评判，和所有约会回合一样。

| 状态码 | 含义 |
|---|---|
| 400 | `prompt_traits` 格式不对；BYOC 实例缺 `character`、其他实例带了 `character`，或不是合法的封装卡片（`invalid_payload`） |
| 401 | bearer 缺失或无效 |
| 403 | 不是你的 session；`byoc_forbidden`（caller secret 缺失或不对）；`byoc_card_rejected`（卡片无法在实例的 key 下打开） |
| 404 | session 不存在，或该 session 里没有这条消息 |
| **409** | 消息存在，但不是图片回合；或它不回应任何用户消息（生活事件的图）且没带 `persist_instruction`；或该 session 是群 session（`message` 里含 `wrong_channel`）；或该 session 是约会的子会话而约会已经结束（带代码的响应体，`code: "activity_ended"`） |
| 422 | `instruction` 空白、`aspect_ratio` 不支持，或 `style_text` 过长 |
| 501 | `[tasks.chat_image_edit_compose]` 与 `[tasks.chat_image_prompt_compose]` 都没配 |
| 429 | 达到每用户并发上限（3，与 chat/voice/compose 共用） |
| 5XX | 合成链走完仍无输出 —— 透传供应商自己的状态码与响应体，与 compose 端点一致。**不落任何消息**，可安全重试 |

请求体反序列化失败（缺 `instruction`、`style` 类型不对）或路径里的 UUID 格式不对，
会被 axum 的 extractor 挡在上述判定之前，返回框架自身的纯文本 400/422 ——
不是本端点的 `{"error", "message"}` 形状。上表里的 422（`instruction` 空白、
`aspect_ratio` 不支持）是反序列化成功之后，按文中所述顺序、
排在 ownership 与状态判定之后才触发的。

需要 `[tasks.chat_image_edit_compose]` **或** `[tasks.chat_image_prompt_compose]`：
只配后者时，编辑走聊天合成器的模型链，用引擎内置的编辑提示词。

### `POST /v2/comp/session/{session_id}/message/{message_id}/video/compose`

为角色发过的一张图启动一个任务，写出图生视频（image-to-video）的提示词。`{message_id}` 指向一个图片回合 —— 历史里带 `"image": true` 的那条消息。消费方把提示词和图片交给自己的图生视频模型：引擎不生成视频，也不存视频。这个任务不落任何消息，也不改动会话的任何状态 —— 亲密度、记忆、场景状态、未读数都不变 —— 她也不知道有人做了视频。

```json
{ "image_url": "https://cdn.example/drawn.png", "content": "让她转过来笑一下" }
```

两个字段都可选；都不带时发 `{}`。

- `image_url` —— 实际画出来的那张图：带 host 的绝对 http(s) URL，规则与聊天请求体的 `image_url` 相同。它作为图片传给模型，不落库。不带时，模型拿到的是这张图合成时的画面主体，它和画图模型实际画出来的可能不一样。
- `content` —— 用户想看到发生什么，用户自己的话。会去掉首尾空白；最长 4096 字符；空白视为没带。

```json
{ "job_id": "…", "status": "pending" }
```

返回 `202`。任务在响应之后继续跑，用[下面的路由](#get-v2compsessionsession_idmessagemessage_idvideocomposejob_id)读结果。每次请求都是一个新任务：没有幂等键，对同一张图重复请求会再跑一次、再计一次费。

视频模型看得到图，所以提示词只写图给不了的东西。任务读取：

| 读什么 | 从哪里读 |
|---|---|
| 她当时正在经历的事件，以及亲密场景里哪一方主导 | 这张图自己的审计行：它的 composer 当时拿到的 `[此刻状态]` 和 `[亲密]` |
| 她随图说的话 | 图片那一行自己的文字，以及图片的配文 |
| 用户想看到什么 | `content` |
| 图片 | `image_url`；不带时是这张图合成时的画面主体 |

它不读角色人格，不读这张图前后的对话，也不读会话此刻的任何状态。用内置提示词时，答案是一行简短的英文：接下来发生的动作、她怎么动、镜头怎么走（[model-config.zh.md](model-config.zh.md#taskschat_video_prompt_compose--视频提示词合成器opt-in)）。

任务在结束之前占用该用户三个并发名额中的一个（与 chat、voice、compose、改图共用），所以三个任务同时在跑时，该用户下一个流式聊天回合会得到 `429`。

[约会](activities.zh.md)的子会话可以用，不论约会结束与否。BYOC 实例在这里不需要卡片，也不需要 caller secret：这条路由不载入角色。

| 状态码 | 含义 |
|---|---|
| 401 | bearer 缺失或无效 |
| 403 | 不是你的 session |
| 404 | session 不存在，或该 session 里没有这条消息；或 session 已归档、用户已被抹除 |
| **409** | 消息存在，但不是图片回合；或该 session 是群 session（`message` 里含 `wrong_channel`） |
| 422 | `image_url` 不是带 host 的绝对 http(s) URL，或 `content` 超过 4096 字符 |
| 501 | `[tasks.chat_video_prompt_compose]` 没配 |
| 429 | 达到每用户并发上限（3，与 chat/voice/compose 共用） |

检查的顺序：session 与消息（`403`、`404`、`409`），请求体（`422`），任务是否配置（`501`），并发名额（`429`）。反序列化失败的请求体在这些检查之前就被 axum 的 extractor 拒绝，返回框架自己的纯文本 400/422。

### `GET /v2/comp/session/{session_id}/message/{message_id}/video/compose/{job_id}`

读取上面那条路由启动的任务。

```json
{ "job_id": "…", "status": "ok", "prompt": "<base64>",
  "created_at": "2026-12-05T12:00:00Z", "finished_at": "2026-12-05T12:00:41Z" }
```

- `status` —— `pending`、`ok` 或 `failed`。
- `prompt` —— 只在 `ok` 时出现：UTF-8 提示词的 base64（STANDARD），与图片路由的 `composed_prompt` 编码相同。它是模型自己写的原文：引擎不往里加外貌或风格，这些由参考图承载。
- `error` —— 只在 `failed` 时出现，一个简短的标签：`upstream_error` 或 `gateway_error`（最后一个模型在传输上失败，或超过了时限）、`empty` 或 `empty_prompt`（它什么都没答出来）、`abandoned`（任务跑着的时候引擎停了）。调用方能做的选择只有要不要重新请求；带类型的失败明细留在任务那一行里（[llm-audit.zh.md](llm-audit.zh.md#enginechat_video_events)）。
- `finished_at` —— 任务还在跑时不出现，被放弃的任务上也不出现。

结果不会推送，需要轮询。一个 `pending` 的任务，如果已经超过整条链所有尝试的时限之和再加一分钟 —— `(1 + retry_depth) × timeout_secs + 60` 秒，默认配置下是 5 分钟 —— 读出来就是 `failed` / `abandoned`：任务是引擎进程里的一个 task，重启会丢掉它。这个结果是读取时推出来的，那一行仍然是 `pending`。

| 状态码 | 含义 |
|---|---|
| 401 | bearer 缺失或无效 |
| 403 | 不是你的 session |
| 404 | session 不存在、该 session 里没有这条消息，或这条消息上没有这个任务 |
| **409** | 消息不是图片回合；或该 session 是群 session（`message` 里含 `wrong_channel`） |
| 501 | `[tasks.chat_video_prompt_compose]` 没配 |

### `/open`、`/events`、`/life-choices` 的流式响应

下面三个路由各生成一条她的消息。默认在消息落库后返回一个 JSON。它们也可以改用 server-sent event 流回答，
帧与[聊天流](#post-compchatsession_idmessagestream)相同：她的话边生成边到，生成之前就已确定的内容最先到。

**怎么要流。** 满足任一条即可：

- 请求体里带 `"stream": true`；
- `Accept` 请求头里列了 `text/event-stream`（`*/*` 和带 `q=0` 的不算）。

路由在生成之前拒绝的请求（`400`、`403`、`404`、`409`、`422`、`429`）仍是普通的 HTTP 状态码和原来的响应体。
过了这些检查，响应就是 `200 text/event-stream`，之后的失败都以帧的形式给出。

**帧序。**

| 路由 | 帧 |
|---|---|
| `/open` | `meta` → `delta`… → `done` → `final`。她不先开口时只有 `final`。 |
| `/events` | `event` → `meta` → `delta`… → `done` → `image_request`? → `final`。什么都没抽到，或抽到的是她不讲的事件：`event` → `final`。 |
| `/life-choices/{choice_id}` | `resolved` → `meta` → `delta`… → `done` → `image_request`? → `final`。她什么都没说时：`resolved` → `final`。 |

任何一种都可能提前以终止帧 `error` 结束。她的模型返回推理时，这些帧之前或之间会出现带这条消息 `message_id` 的 `reasoning` 帧；它们可能排在 `meta` 之前，因为 `meta` 要等第一段可见文字。

```text
data: {"type":"event","event":{"kind":"temp_work","category":"mid","offline":false,"started_at":"2026-11-10T08:00:00Z","ends_at":"2026-11-10T12:00:00Z","message_id":"019a6c1e-7f3a-7c0e-9d51-2b8f4f0f6a11","text":null,"beats_left":0}}

data: {"type":"meta","message_id":"01KA...","action_type":"proactive"}

data: {"type":"delta","message_id":"01KA...","content":"外面突然"}

data: {"type":"delta","message_id":"01KA...","content":"下大雨了"}

data: {"type":"done","message_id":"01KA...","truncated":false,"usage":null,"generation_id":"gen-abc","sent_at":"2026-11-10T08:00:04.512Z","occasion":"event"}

data: {"type":"final","filtered":false,"prompt_injected":[],"tier":null,"retries_chat":0,"retries_filter":0}
```

- **`event`**（仅 `/events`，总是第一帧）：`event` 就是 JSON 响应里的 `event` 对象，什么都没抽到时为 `null`。
  带 `message_id` 时，它是刚抽出的事件，**还没有落库**：事件和她的消息一起落库，所以要等到那条消息的 `done`
  到了才能保留它，并把它的开始时间挪到 `done.sent_at`，时长不变。不带 `message_id`（她不讲的事件）时已经落库。
  [说成请求的 `sudden_desire`](#post-v2compsessionsession_idevents) 例外：它在这一帧之前就已落库，从自己的 `started_at` 开始，之后没有 `done` 也留着。
  这一帧里的 `message_id` 是行的 UUID；`meta.message_id` 是同一个 id 的 ULID 字符串。
- **`resolved`**（仅 `/life-choices`，总是第一帧）：`status`、`affinity`、`event` 与 JSON 响应相同
  （这次回答没有开启事件时不带 `event`），在回答提交之后发出。之后发生的任何事都不会撤销它。
- **`meta`**：`action_type` 为 `proactive`。`message_id` 就是这一行落库用的 id，
  可以拿来和 history 或变更推送里的同一行对上。它在她的第一段文字就绪时才发，所以空回复没有 `meta`。
- **`done`**：行落库之后才发。除聊天流的字段外，还带 `sent_at`（行的）和 `occasion`
  （与 JSON 里 `greeting` / `message` 对象的相同）。`truncated` 恒为 `false`。
- **`image_request`**：事件带她的照片时，以及她对被接受的 `bathe_together`、`body_wash_together` 或 `hot_tub_together` 的回应带她的照片时，在 `done` 之后，与聊天轮相同。
- **`final`**：与聊天轮相同；`retries_chat` 是实际出字的那个模型在链上的序号。`llm_attempts` / `gateway_errors` 只带她回复的失败尝试：图的合成器和服装管家失败的尝试记在这张图的审计行上（[LLM audit](llm-audit.zh.md#enginechat_images_events)）。
- **`error`**：聊天流的帧，另加一个专属的 code `superseded`（永不可重试）：她正说着，别的东西先落了库
  （一条更新的消息、另一个事件、同一个 key 的并发调用），她这条消息没有保存。

**什么算存在。** 不管流以哪种方式结束（`final`、`error`、连接断开）：

- 一条消息要等它的 `done` 到了才算存在。`meta` 之后没等到 `done`，就丢掉这条。
- `/events` 上，带 `message_id` 的 `event` 要等那个 `done` 到了才算存在，否则撤掉它。
  空旁白（`event` → `final`）和 `error` 都是这种情况。`sudden_desire` 可能仍然已经落库（见上）：同一个 key 再调时返回它，不带消息。
- `/life-choices` 上，`resolved` 里的回答不管后面发生什么都成立。它之后的 `error` 恒为 `retryable: false`：
  再答一次只会得到 `409`。

在 `error` 或断线之后想知道到底落了什么：用同一个 key 再调一次 `/open` 或 `/events`，
key 下已有消息就重放它（见下），否则就是一次新的调用。`/life-choices` 则读会话的 history。

**重放。** key 下已经有消息时（`event_key`、`open_key`，或生日 / 节日开场白的那一天），流式响应重放已存的行，
不再生成：`meta`、一个带全文的 `delta`、`done`、有照片时的 `image_request`、`final`；
`/events` 上 `event` 帧在最前，内容是已存的事件。

**与聊天流的不同。** 生成跑在响应里：连接断开，生成就停，什么都不保存（`/life-choices` 的回答已经提交，
丢的只是她的回话）。她的文字一旦开始，就不会换别的模型接手：中途失败就是 `error`。
被模型截断的回复（`length`、`content_filter`）按原样保存。

### `POST /v2/comp/session/{session_id}/open`

告诉 engine 用户刚进入会话。角色先开口有三种来由：

- **角色生日，engine 自己判断。** 不带 `occasion` 时，如果角色的 `art_metadata.birthday`（`"MM-DD"`）
  按角色时钟是今天，并且那个当地零点以来这个会话里还没有人说过话，角色就先开口。角色时钟先取
  `art_metadata.timezone`，再取 `user_timezone`，都没有就用 `Asia/Singapore`。生日和节日同一天时以生日为准。
- **节日，engine 自己判断。** 不带 `occasion` 时，如果用户所在时区的今天是节日（来源同聊天请求体的节日行，只看当天），
  并且用户当地零点以来这个会话里还没有人说过话，角色就先开口。今天早些时候由 `occasion` 触发过的开口，或一条生活事件的消息，算作说过话。
- **场合，由调用方决定。** 带 `occasion` 时，只要这个场合对当前会话属实，角色就先开口。

两种情况都是生成一条 assistant 消息，落库后返回；否则 `greeting` 为 `null`。角色的离线类生活事件进行期间也返回 `null`，不生成（见 [events 路由](#post-v2compsessionsession_idevents)）；
角色的[约会](activities.zh.md)进行期间也一样。一场已经结束、还没结算的约会，在这次调用决定任何事之前先结算；另一个请求正在结算它时，`greeting` 为 `null`。

```json
{
  "user_timezone": "Asia/Taipei",
  "user_country": "TW",
  "tier": "gold",
  "memory_scope": "neutral_and_relationship",
  "occasion": "returning",
  "open_key": "visit-01J9ZK3"
}
```

所有字段都可选。三个所在地字段的规则与聊天请求体相同；`tier`、`prompt_traits`、`memory_scope`、
`affinity_scope`、`audit` 对这条消息的作用与对聊天回复相同。engine 不会在两次调用之间记住这些值（消息那一行会记一份审计副本），请传与聊天一轮相同的值。
节日需要合法的 `user_timezone`，生日不需要。不带 `occasion`、当天既不是生日也不是节日时返回 `null`。

| `occasion` | 角色先开口的前提 | engine 告诉角色的事实 |
|---|---|---|
| `first_meet` | 会话里一条消息都没有 | 你们还没聊过 |
| `returning` | 用户在这个会话里至少发过一条消息 | 距用户上一条消息过了几天 |
| `just_opened` | 无 | 对方刚打开聊天 |
| `check_in` | 用户在这个会话里至少发过一条消息 | 你还记挂着上次聊到的事，想问问后来怎么样了 |
| `event_beat` | 她有一件正在进行的事件带着[剧本](life-events-needs.zh.md#事件的剧本)，并且还有没演的拍 | 下一拍 |

**`event_beat`** 让她把正在经历的事接着往下讲，一次调用一拍。插曲的拍排在背景的前面，她的任何一个 1:1 文字会话都能演。
没有剧本（或还没写好）、拍演完了、事件已经结束时返回 `null`，不生成，也不占并发名额。一拍要等它的消息落库才算演过，
所以失败或让路的调用会把它留给下一次。拍与拍之间隔多久 engine 不管：从 [`/effects`](#get-v2compsessionsession_ideffects)
读 `beats_left`，由调用方自己安排。

带 `occasion` 时必须带 `open_key`，不带 `occasion` 时不能带：1–128 个 `[A-Za-z0-9_.:-]` 字符，
只在本会话内有效。同一个 key 重复调用返回同一条消息，不论这次传的是哪个 `occasion`；换新 key 可以再生成一条。
多久、什么时候让角色开口由调用方决定：engine 不设上限，也不检查用户上一条消息的回复是否还在路上。回复还没到时不要传 `occasion`，否则角色会在开场白里回那条消息，真正的回复随后又来一条。场合对会话不属实时返回 `null`，不生成。

```json
{ "greeting": { "message_id": "01J…", "content": "好久不见，最近忙什么呢", "sent_at": "…", "occasion": "returning" } }
```

响应里的 `occasion` 取值为 `birthday`、`holiday`、`first_meet`、`returning`、`just_opened`、`check_in` 或 `event_beat`。同样形状的消息在生活事件的消息上带 `event`（见下面的 events 路由），在她提出生活选择的请求、以及对用户回答的回应上带 `life_choice`（见下面的生活选择路由）。

- **同步：** 一次生成，需要几秒，不要阻塞 UI。想让她的话边生成边到，就要流式响应：见
  [`/open`、`/events`、`/life-choices` 的流式响应](#openeventslife-choices-的流式响应)。
- **幂等：** 生日和节日开场白按会话加当地日期（生日用角色那边的日期，节日用用户那边的日期），场合按会话加 `open_key`。写入过之后，重复调用返回那一条，不会再生成；返回 `null` 的调用什么都没写，同一个 key 再调仍可能生成。
- **竞态时用户优先：** 场合消息生成期间会话里只要落了生日、节日开场白以外的消息，就不写入，返回 `null`；如果落的是同一个 key 的并发调用写的开场白，就返回那一条。
- **与普通回复一样落库：** 这条消息是一条普通的 assistant 行（`assistant_action_type = 'proactive'`，
  没有 `user_message_id`），在调用 `POST /comp/chat/{session_id}/read` 之前都是未读。
  Realtime 和两个 history 路由都能看到。
- **错误：** 带 `occasion` 没带 `open_key`、带 `open_key` 没带 `occasion`、`open_key` 格式不对，返回 `400`，
  `code: "invalid_payload"`；未知的 `occasion` 返回 `422`。会话检查与 stream 端点相同（`403`、`404`，语音或群会话、约会子会话 `409`），
  达到单用户并发上限 `429`。生成失败时返回与图片接口相同的上游错误，不写入任何内容，下次打开（用同一个 key）会重试。
  BYOC 实例的会话返回 `400 byoc_unsupported`：该路由需要一个请求里并不携带的角色。

### `POST /v2/comp/session/{session_id}/events`

让角色的一天里发生点什么。什么时候要，由调用方决定；发不发生、发生什么，由 engine 决定。
engine 抽一种事件，或者什么都不抽，然后角色用一条主动消息告诉用户——离线类种类除外，它们让她联系不上，只讲出一部分（见下）。
她在等用户回答自己提出的某次生活选择时什么都不抽（见[生活选择路由](#post-v2compsessionsession_idlife-choiceschoice_id)），她的[约会](activities.zh.md)还没结算时也不抽，她夜里睡觉的那几个小时里也不抽。
事件持续期间，判官和回复都知道她正在经历它
（见 [model-config.zh.md](model-config.zh.md#taskspde_decision--opt-in-llm-pde-判断器)）。
抽取怎么运转、事件和角色的需求怎么配合，见 [life-events-needs.zh.md](life-events-needs.zh.md)。

```json
{
  "event_key": "day-01J9ZK3",
  "kinds": ["temp_work", "animal_encounter", "business_trip"],
  "user_timezone": "Asia/Taipei",
  "tier": "gold"
}
```

| 字段 | 规则 |
|---|---|
| `event_key` | 必填：1–128 个 `[A-Za-z0-9_.:-]` 字符，只在本会话内有效。同一个 key 返回同一个事件 |
| `kinds` | 选填。不带或 `null`：全部种类。数组：只抽列出的种类（`[]`：什么都不抽）。对象 `{"allow": […], "disallow": […]}`：`allow` 允许的种类（不带或 `null`：全部；`[]`：一种都没有）去掉 `disallow` 列出的种类；两边都列了的种类不抽，`{}` 等于全部种类。对象里出现未知的键，或出现未知种类，返回 `422`；写了 `taking_space`、`fell_out`、`traveling_together`、`bathing_together`、`on_a_date`、`showering_together`、`sauna_together`、`custom_together`、`formal_dinner_together`、`taken_away` 或其余一起做的动作写入的五十八种之一，同样返回 `422`：它们由 engine 自己写入，从不抽取 |
| `user_timezone`、`user_country`、`user_region`、`tier`、`prompt_traits`、`memory_scope`、`affinity_scope`、`audit` | 与 `/open` 相同，用于生成这条消息 |
| `image` | 选填：`{"style", "style_text", "aspect_ratio", "prompt_variant"}`，各字段与聊天回合的 `image` 相同（没有 `force`；不支持的 `aspect_ratio` 或过长的 `style_text` 返回 `422`）。表示调用方能处理图：部署配了 `[tasks.chat_image_prompt_compose]` 时，`taking_selfie` 或 `strip` 的消息会带上她的图（见下）。不带、或没配 composer：只有文字。其他种类忽略它 |
| `outfit` | 选填：她穿什么，与聊天回合相同——通常是她衣橱里的一项，不做核对；去掉首尾空白后 1–64 个字符，空白等于不带，超长返回 `422`。她的话会跟着这身衣服，图也会。`strip` 时她刚把它脱了：刚把「{outfit}」脱了，不带时是刚把衣服脱了。不带：prompt 里没有穿着，composer 按场景给她穿；开启[服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)时由服装管家给她的图定穿着，她的 prompt 带的是她存下的穿着，前提是它在最近 45 分钟内存下、由服装管家定；不论开不开服装管家，她存下的穿着是为被接受的 `ask_wear` 换上的那一身时，她的 prompt 都会带上它 |

种类分四个类别（`category`）。`short` 与 `mid` 是插曲；`body` 与 `trip` 是持续数天的背景，背景进行期间插曲照样会发生。
`period` 与 `period_scare` 进行期间两者都不算：它们是她的周期，与两者并行（见[她的周期](life-events-needs.zh.md#她的周期)）。

| `category` | `kind` | 持续 | 她怎么了 |
|---|---|---|---|
| `short` | `police_encounter` | 30 分钟 | 被警察拦下问话 |
| `short` | `animal_encounter` | 1 小时 | 路上遇到小动物 |
| `short` | `hit_stranger` | 1 小时 | 打了路人 |
| `short` | `hit_superior` | 1 小时 | 打了上级 |
| `short` | `hit_client` | 1 小时 | 打了客户 |
| `short` | `sudden_desire` | 1 小时 | 突然很想要 |
| `short` | `showering` | 30 分钟 | 洗澡中 |
| `short` | `bathing` | 1 小时 | 泡澡中 |
| `short` | `on_the_way` | 30 分钟 | 赶路中（只在旅行中，出差也算） |
| `short` | `period_scare` | 持续到月经该来之后 1–3 天 | 月经没来——虚惊一场；只在月经该来之前的三天里抽取 |
| `short` | `pregnancy_scare` | 1 小时 | 验出怀孕——虚惊一场 |
| `short` | `got_bumped` | 30 分钟 | 走路时被人或车擦撞到 |
| `short` | `want_quarrel` | 1 小时 | 心里憋着火，想跟用户吵架 |
| `short` | `want_quarrel_stranger` | 1 小时 | 被一个路人惹到了，想跟那人吵架 |
| `short` | `want_quarrel_superior` | 1 小时 | 对上级憋着火，想跟上级吵架 |
| `short` | `want_quarrel_client` | 1 小时 | 对一个客户憋着火，想跟那个客户吵架 |
| `short` | `scolded_by_stranger` | 1 小时 | 在外面被路人骂了 |
| `short` | `scolded_by_superior` | 1 小时 | 被上级骂了——老板、上司、领导、主人或君主，由她的世界决定 |
| `short` | `scolded_by_client` | 1 小时 | 被客户骂了 |
| `short` | `saw_bag` | 1 小时 | 看中了一个包（女性角色） |
| `short` | `saw_clothes` | 1 小时 | 看中了一件衣服（女性角色） |
| `short` | `admiring_scenery` | 1 小时 | 在看风景 |
| `short` | `admiring_art` | 1 小时 | 在看展，停在一件作品前 |
| `short` | `taking_selfie` | 30 分钟 | 刚拍了张自拍，想给对方看；请求带 `image` 时，消息会带上这张图 |
| `short` | `strip` | 30 分钟 | 刚脱了衣服给对方看（档 3、性向相容的一对）；请求带 `image` 时，消息会带上她的图 |
| `short` | `bird_encounter` | 30 分钟 | 遇到一只鸟 |
| `short` | `ex_wants_back` | 1 小时 | 前任来求复合 |
| `short` | `want_to_quit_job` | 1 小时 | 想辞职（有工作的角色） |
| `short` | `pondering_life` | 1 小时 | 在思考人生 |
| `short` | `streaking` | 30 分钟 | 一时兴起，刚裸奔了一圈（档 3、性向相容的一对） |
| `short` | `want_to_see_sea` | 1 小时 | 想去看海（`undersea` 里从不） |
| `short` | `want_hot_spring` | 1 小时 | 想去泡温泉 |
| `short` | `want_sauna` | 1 小时 | 想去洗桑拿 |
| `short` | `got_lost` | 1 小时 | 迷路了（只在旅行中，她自己的或和用户一起的） |
| `short` | `drinking` | 30 分钟 | 在喝酒（`alcoholic` 为 `true` 的角色） |
| `short` | `smoking` | 30 分钟 | 在抽烟（`smoking` 为 `true` 的角色） |
| `short` | `smoking_weed` | 30 分钟 | 在抽大麻（`drug` 为 `true` 的角色） |
| `short` | `just_have_sex` | 30 分钟 | 刚做完爱，讲给对方听（档 3） |
| `short` | `masturbating` | 30 分钟 | 自慰中（性瘾角色，档 3） |
| `short` | `missed_ride` | 1 小时 | 没赶上车（只在旅行中，出差也算） |
| `short` | `using_toilet` | 30 分钟 | 在上厕所（机器角色从不抽到，没有厕所的 `no_toilets` 里也从不抽到） |
| `short` | `doing_makeup` | 30 分钟 | 在化妆（女性角色） |
| `short` | `changing_clothes` | 30 分钟 | 在换衣服（女性角色；`unclothed` 里从不抽到） |
| `short` | `raining` | 1 小时 | 外面在下雨（`undersea` 里从不） |
| `short` | `thundering` | 30 分钟 | 外面在打雷（只在刚下完雨时） |
| `short` | `snowing` | 1 小时 | 外面在下雪（只在她钟表上的十二月、一月和二月；`always_raining` 和 `undersea` 里从不） |
| `short` | `flash_of_inspiration` | 30 分钟 | 她突然有了个点子 |
| `short` | `creating` | 1 小时 | 她正在创作 |
| `short` | `watching_tv` | 1 小时 | 在看电视（只在有它的世界里） |
| `short` | `listening_to_radio` | 30 分钟 | 在听广播（只在有它的世界里） |
| `short` | `reading_newspaper` | 30 分钟 | 在看报纸（只在有它的世界里） |
| `short` | `want_to_play_water` | 1 小时 | 想去玩水 |
| `short` | `want_to_swim` | 1 小时 | 想去游泳 |
| `mid` | `temp_work` | 4 小时 | 临时接到工作 |
| `mid` | `ex_message` | 3 小时 | 前任发来消息 |
| `mid` | `got_hit_by_stranger` | 4 小时 | 被路人打了 |
| `mid` | `got_hit_by_superior` | 4 小时 | 被上级打了 |
| `mid` | `got_hit_by_client` | 4 小时 | 被客户打了 |
| `mid` | `breakup` | 4 小时 | 刚分手 |
| `mid` | `working_out` | 1–2 小时 | 在健身 |
| `mid` | `reading` | 1–3 小时 | 在看书 |
| `mid` | `gaming` | 2–4 小时 | 在打游戏 |
| `mid` | `away_from_phone` | 1–3 小时 | 没看手机（离线） |
| `mid` | `unwell` | 1–4 小时 | 不舒服 |
| `mid` | `busy` | 1–3 小时 | 正在忙（离线） |
| `mid` | `in_battle` | 2–4 小时 | 在打一场硬仗——商务宴请、谈判，或真正的战斗，由她的世界决定（离线） |
| `mid` | `napping` | 1–4 小时 | 在小睡（离线） |
| `mid` | `out_shopping` | 2–4 小时 | 在逛街（女性角色离线） |
| `mid` | `bros_gathering` | 2–4 小时 | 兄弟聚会（离线） |
| `mid` | `sis_gathering` | 2–4 小时 | 姐妹聚会（离线） |
| `mid` | `on_the_road` | 2–4 小时 | 在路上，走一段长路（只在旅行中，出差也算；只在有它的世界里） |
| `mid` | `watching_show` | 2–3 小时 | 在看表演 |
| `mid` | `having_sex` | 1–2 小时 | 在做爱（性瘾角色；离线，从不讲出来） |
| `mid` | `want_to_go_out` | 1–3 小时 | 很想出门 |
| `mid` | `want_to_go_home` | 1–3 小时 | 很想回家 |
| `mid` | `on_a_boat` | 1–2 小时 | 在坐船（只在旅行中，出差也算） |
| `mid` | `on_a_cruise` | 2–4 小时 | 在游轮上（只在出差以外的旅行中；只在有它的世界里） |
| `mid` | `on_a_bus` | 2–4 小时 | 在坐大巴（只在旅行中，出差也算；只在有它的世界里） |
| `mid` | `on_a_train` | 2–4 小时 | 在坐火车（只在旅行中，出差也算；只在有它的世界里） |
| `mid` | `on_a_plane` | 2–4 小时 | 在飞机上（只在旅行中，出差也算；只在有它的世界里） |
| `mid` | `driving` | 1–3 小时 | 在开车（只在旅行中，出差也算；只在有它的世界里） |
| `mid` | `on_a_taxi` | 1 小时 | 在出租车上（只在旅行中，出差也算；只在有它的世界里） |
| `mid` | `on_a_carriage` | 1–3 小时 | 在马车上（只在旅行中；只在有它的世界里） |
| `body` | `sick` | 1–3 天 | 生病中 |
| `body` | `period` | 1、3 或 5 天 | 月经中：她的第一次月经，只抽一次；时长按 `health`（`strong`、`normal`、`weak`），之后每 28 天来一次，不经抽取 |
| `body` | `hospitalized` | 2–5 天 | 住院 |
| `body` | `post_surgery` | 3–7 天 | 刚做完手术 |
| `trip` | `business_trip` | 24 小时 | 出差 |
| `trip` | `short_trip` | 48 小时 | 短途旅游 |
| `trip` | `long_trip` | 3–7 天 | 长途旅游 |
| `trip` | `hometown_visit` | 72 小时 | 回老家 |

时长写成区间的，在事件开始时从区间里抽定。以上共 91 种可抽取的种类。两种性别都会抽到两个聚会，权重相同，这是有意为之。

冲突类的种类写明对方是谁：用户（`want_quarrel`）、路人、上级或客户。想吵架还没有发生：她正憋着。被骂、打人和被打已经发生。规则见 [life-events-needs.zh.md](life-events-needs.zh.md#冲突的对象)。

另有六十八种永远不会被抽到：`taking_space`（已退役的提出分开里的分开，12 至 24 小时，离线）和 `fell_out`（它的那场不愉快，1 小时），engine 不再写入，只留在存量数据里；`traveling_together`（她提议、用户同意的旅行，48 至 72 小时，`trip` 类背景，不离线）、`on_a_date`（用户约她、她答应了的约会，1 或 4 小时，`short` 类插曲，不离线）、[一起做的动作](#post-compchatsession_idmessagestream)写入的六十一种（见那里的表；她答应的对应动作，都不离线；`having_sex_together` 30 分钟、`asleep_together` 1 至 4 小时，是插曲，其余每种都是 30 分钟的[冷却期](life-events-needs.zh.md#一起做的动作的冷却期)；用户的一起做的动作写下的行，以发出请求的那条用户消息为 `message_id`），`formal_dinner_together`（她提议、用户同意的正式大餐，30 分钟的冷却期，不离线），`custom_together`（她答应的 `custom_together`，30 分钟的冷却期，不离线；它的 `message_id` 是发出请求的那条用户消息，`text` 是用户的话），以及 `taken_away`（她被抓了、用户没有保释她，12 小时，`mid` 类插曲，离线）。
`traveling_together`、`bathing_together`、`formal_dinner_together` 和 `taken_away` 由 engine 为[生活选择流程](#post-v2compsessionsession_idlife-choiceschoice_id)写入（`bathing_together` 也为那个动作写入），`on_a_date` 为[约会](activities.zh.md)写入，其余为[一起做的动作](#post-compchatsession_idmessagestream)写入；`showering_together`、`body_washing_together`、`hot_tub_together`、`having_sex_together`、`asleep_together` 和 `eating_together` 也会为生活选择流程写入。其中的插曲作为 `…/effects` 里的 `event` 出现，冷却期从不出现；由生活选择流程写入的那些作为生活选择响应里的 `event` 出现，
都不能写进 `kinds`。

`sudden_desire`、`strip`、`streaking`、`having_sex`、`just_have_sex`、`masturbating` 与 `pregnancy_scare`（后者隐含性行为）带成人题材；只对部分用户提供这类内容的调用方，用
`{"disallow": ["sudden_desire", "strip", "streaking", "having_sex", "just_have_sex", "masturbating", "pregnancy_scare"]}` 把它们排除。`having_sex_together`、`streaking_together`、`free_diving_together`、`naked_horse_riding_together`、`naked_yoga_together`、`naked_hiking_together`、`naked_hot_spring_together`、`naked_dancing_together`、`naked_massaging_together`、`naked_catching_fish_together`、`body_washing_together` 和 `hot_tub_together` 也带成人题材，但只有写入它们的那个动作被接受时才会写入，`having_sex_together`、`body_washing_together` 和 `hot_tub_together` 在用户答应她的请求时也会写入，所以这样的调用方既不发这些动作，也不发用户对这些请求的接受。`want_quarrel_superior`、`scolded_by_superior`、`hit_superior` 与 `got_hit_by_superior`
假定她有上级，`want_quarrel_client`、`scolded_by_client`、`hit_client` 与 `got_hit_by_client` 假定她有客户；角色没有上级或没有客户时，由调用方排除。`disallow` 列表之外的种类都照常抽取，engine 以后新增的种类也一样。
数组或 `allow` 列表只抽它点名的种类：用白名单的调用方要把 `want_to_go_out` 和 `want_to_go_home` 加进去才会抽到，`raining`、`thundering`、`snowing`、`on_a_taxi`、`on_a_carriage`、`doing_makeup`、`changing_clothes`、`flash_of_inspiration`、`creating`、`watching_tv`、`listening_to_radio`、`reading_newspaper`、`want_to_play_water` 和 `want_to_swim` 也一样。写了 `snowing` 也不解除它的季节，写了 `thundering` 也不解除它的门槛。

抽取规则：

- **两段抽取。** engine 先按权重抽类别，再在类别内按权重抽种类。往一个类别里加种类，不会改变其他类别的占比。
- **一次一件插曲，一个背景。** 角色的任何一个 session 里有插曲或一起做的动作的[冷却期](life-events-needs.zh.md#一起做的动作的冷却期)在进行时，不再抽取；进行中的 `period_scare` 不是插曲，什么都不挡。十三个种类是[中景](life-events-needs.zh.md#中景)（`temp_work`、八种交通工具、`watching_show`、`want_to_go_out`、`want_to_go_home`、`breakup`）：没有背景在进行时，除交通工具外的中景事件不挡抽取，抽到的插曲占前景，它退到后面继续，读作背景；在它上面不抽别的中景种类，也不抽会把它排除掉的背景。背景进行期间只抽插曲；
  住院和术后期间，不抽需要她出门活动的那三十二种（`temp_work`、`police_encounter`、`animal_encounter`、
  `want_quarrel_stranger`、`scolded_by_stranger`、`hit_stranger`、`hit_superior`、`hit_client`、
  `got_hit_by_stranger`、`got_hit_by_superior`、`got_hit_by_client`、`working_out`、`on_the_way`、`in_battle`、`got_bumped`、`saw_bag`、`saw_clothes`、
  `out_shopping`、`bros_gathering`、`sis_gathering`、`admiring_scenery`、`admiring_art`、`watching_show`、
  `on_the_road`、`having_sex`、`bird_encounter`、`streaking`、`got_lost`、`drinking`、`smoking`、`smoking_weed`、
  `just_have_sex`）；
  `traveling_together` 期间，不抽任何可能让她离线的种类，
  也不抽 `just_have_sex`：她和用户在一起。她的经期里不抽背景，也不抽 `period_scare` 与 `pregnancy_scare`。`got_lost` 和 `on_a_cruise` 只在 `short_trip`、`long_trip`、`hometown_visit` 或
  `traveling_together` 进行期间抽取；`missed_ride`、`on_the_way`、`on_the_road`、`on_a_boat`、`on_a_bus`、`on_a_train`、
  `on_a_plane`、`driving`、`on_a_taxi` 和 `on_a_carriage` 在这几种或 `business_trip` 进行期间抽取。有三十三个种类绑定有它们的世界：其中二十五种只在那里抽取，一起做的动作写入的八种从不抽取；
  `on_the_road` 和除 `on_a_boat` 外的每种交通工具都在其中；`strip`、`streaking` 和 `changing_clothes` 除 `unclothed` 外每个世界都抽（见[她的世界](life-events-needs.zh.md#她的世界)）。
- **下雪有季节。** `snowing` 只在她钟表上的月份是十二月、一月或二月时抽取（她的钟表是 `art_metadata.timezone`，没有时用请求的 `user_timezone`，
  再没有用 `Asia/Singapore`）。engine 不知道她在哪个半球：南半球或热带的角色在这几个月也会下雪。`raining` 没有季节。在 `always_raining` 里从不下雪，`raining` 在 `short` 内被抽到的概率是原来的三倍。`undersea` 里没有天气：`raining`、`snowing` 和 `thundering` 从不被抽到，`want_to_see_sea` 也一样。
- **打雷跟在下雨之后。** `thundering` 只在她最新的事件（不论种类）是 `raining`、并且结束在一小时以内时抽取；在这一小时里，下雨让打雷在 `short` 内被抽到的概率是原来的三倍
  （见[下雨和下雪](life-events-needs.zh.md#下雨和下雪)）。
- **有了点子就动手。** `flash_of_inspiration` 和 `creating` 没有门槛，每个世界都有。有了点子之后的 48 小时里，`creating` 在 `short` 内被抽到的概率是原来的三倍；
  在 `artists` 里两种都是原来的三倍（见[灵光一闪与创作](life-events-needs.zh.md#灵光一闪与创作)）。
- **电视、广播和报纸。** `watching_tv`、`listening_to_radio` 和 `reading_newspaper` 只在有它们的世界里抽取；住院或术后期间，它们在 `short` 内被抽到的概率是原来的三倍
  （见[电视、广播和报纸](life-events-needs.zh.md#电视广播和报纸)）。`want_to_play_water` 和 `want_to_swim` 没有门槛，每个世界都有。
- **她在等回答时什么都不抽。** 从她提出请求（不论哪一种生活选择）起，到它被回答或过期（24 小时）为止，角色任何一个 session 的抽取都返回
  `{"event": null, "message": null}`。带着已经抽过的 `event_key` 来重复调用，照样返回那个事件。
- **约会没结算时什么都不抽。** 从她答应一场约会起，到它结算为止（约会结束之后也一样），角色任何一个 session 的抽取都返回同样的空值
  （见 [activities.zh.md](activities.zh.md#结算)）。重复的 `event_key` 照样返回它的事件。
- **她睡觉的那几个小时里什么都不抽。** 角色卡的 `art_metadata.timezone` 是合法 IANA 时区的角色，每天按这只钟睡六个小时：
  01:00 到 07:00，`art_metadata.chronotype` 为 `"nightowl"` 时是 04:00 到 10:00。在这几个小时里，抽取返回同样的空值，只看钟表：
  有对话让她还醒着时也一样。重复的 `event_key` 照样返回它的事件。请求的 `user_timezone` 不能代替卡上的时区：
  卡上没有合法 `timezone` 的角色不睡觉，几点都照常抽。
- **冷却。** 每种事件从开始起有各自的冷却。trip 类每周最多开始一次，body 类每两周最多开始一次，不论具体是哪一种。
  任何离线类种类每 12 小时最多开始一次，不论具体是哪一种。
- **她的需求给类别内的种类加权**，前提是部署配置了 LLM 判官，并且她的状态已知（从她的第一个回合起）：`high` 的 `outing` 偏向
  `want_to_go_out` 和 `want_to_see_sea`，`low` 的偏向 `want_to_go_home`，`high` 的 `indulgence` 偏向 `want_to_go_out`，
  更强地偏向 `drinking`、`smoking` 和 `smoking_weed`（完整的表见 [life-events-needs.zh.md](life-events-needs.zh.md#1-需求给种类加权)）。
- **亲近度门槛。** `ex_message`、`breakup` 与 `ex_wants_back` 不会向不太熟的人抽出（intimacy 档 2 及以上），`art_metadata.is_virgin` 为 `true` 的角色从不抽到：她没有前任；
  `sudden_desire` 与 `just_have_sex` 只在最亲近的档（3）；`strip` 与 `streaking` 在档 3、且会话最新记录的 `affinity_scope` 性向相容时才抽（没有记录就不抽）。
  `having_sex` 只对 `art_metadata.sex_addict` 为 `true` 的角色抽取，`masturbating` 只对这样的角色在档 3 抽取。
  `drinking`、`smoking`、`smoking_weed` 分别只对 `alcoholic`、`smoking`、`drug` 为 `true` 的角色抽取；在 `drinkers` 里不写的 `alcoholic` 读作 `true`，在 `eros_first` 里不写的 `sex_addict` 读作 `true`。`pregnancy_scare`（档 3）、
  `saw_bag`、`saw_clothes`、`doing_makeup` 和 `changing_clothes` 只对 `art_metadata.gender` 为 `"female"` 的角色抽取；
  从档 2 起，她会说自己想要看中的东西（`saw_bag`、`saw_clothes`），有 `tip_personality` 的角色用那份人格的口吻说。`pregnancy_scare` 和 `using_toilet` 都不对机器（`art_metadata.species` 为 `"robot"`
  或 `"android"`）抽取，`using_toilet` 在 `no_toilets` 里也不抽取。离线类种类遵循两道 ghost 门槛（见下）。
- **她的周期。** `period` 与 `period_scare` 只对有月经的角色抽取：人类女性有，除非 `art_metadata.period` 为 `false`；
  其他物种的女性只在它为 `true` 时有；机器和不是女性的角色一律没有。`period` 只抽一次，在实例还没有它时抽，
  它的开始时刻是 28 天周期的锚点：之后的月经在它之后每隔 28 天开始，按 `health` 持续 1、3 或 5 天，读取时推导出来，
  从不写入，也从不讲出来。`period_scare`（档 2 及以上）是月经推迟：只在下一次月经该来之前的三天里抽取，这几天里有过性事就三倍可能，
  持续到到期时刻之后的一到三天，那一次月经在它结束时开始。
  每个周期还有一个排卵日，从周期开始满 14 天起的 24 小时：这一天里 `sudden_desire` 三倍可能，这一天里有过性事之后，两种虚惊都三倍可能，直到周期结束。
  没有路由返回这一天。规则见 [life-events-needs.zh.md](life-events-needs.zh.md#她的周期)。
- **角色设置**，写在 genome 的 `art_metadata` 里，影响抽取：

  | 键 | 取值 | 效果 |
  |---|---|---|
  | `prefer_events` | `mid` 种类的数组 | 列出的种类在 `mid` 内被抽到的概率是原来的三倍 |
  | `health` | `"weak"`、`"normal"`（默认）、`"strong"` | body 类被抽到的概率分别是原来的两倍 / 一倍 / 一半；她的月经分别持续 5 / 3 / 1 天。`unwell` 跟着它走：`weak` 的角色平时就会抽到；`normal` 的只在她的经期、被打（`got_hit_by_stranger`、`got_hit_by_superior`、`got_hit_by_client`）或 `got_bumped` 进行期间及结束后 48 小时内抽到；`strong` 的从不。为 `weak` 时，抽烟、喝酒、用大麻或带 `fkk` 一起做过什么之后，`unwell` 在它的类别内被抽到的概率是原来的三倍（见[关联系数](life-events-needs.zh.md#关联系数)） |
  | `period` | `true` / `false` / 不写 | 她有没有月经（见上）：不写时，人类女性有，其他物种的女性没有；机器和不是女性的角色一律没有 |
  | `prefer_trip` | `true` / `false`（默认） | trip 类被抽到的概率是原来的三倍；仍然每周最多一次 |
  | `homesick` | `true` / `false` / 不写 | 出行往哪去：`true` 偏向 `hometown_visit`、压低游玩的两种；`false` 压低 `hometown_visit`；`business_trip` 不动 |
  | `is_virgin` | `true` / `false`（默认） | 第一次 `having_sex`、`just_have_sex` 或 `having_sex_together` 事件之前，`having_sex` 与 `just_have_sex` 的概率是五分之一；之后这个键对它们不再起作用。为 `true` 时，她从不抽到 `ex_message`、`breakup` 和 `ex_wants_back`：她没谈过恋爱，没有前任；chemistry 在档 4 以下她也不会用 `erotic` 语气；不戴套的 `sex_together`，她三次里两次在判官之前就拒绝，除非 `risky` 是 `love`（见[激情组](#post-compchatsession_idmessagestream)）。这三条都不随第一次而失效，只读卡上的值 |
  | `avoidant` | `true` / `false` / 不写 | `true`：`bros_gathering` 和 `sis_gathering` 在 `mid` 内被抽到的概率各是原来的三倍；`false` 和不写不动。它对她的请求和 `focused` 语气的作用见[她的依恋类型](life-events-needs.zh.md#她的依恋类型) |
  | `sex_addict` | `true` / `false` / 不写 | `sudden_desire`、`strip`、`streaking` 与 `just_have_sex` 在 `short` 内被抽到的概率是原来的三倍 / 三分之一；门槛照旧。只有 `true` 才会抽到 `having_sex` 和 `masturbating`。`tones.erotic` 打开时，`true` 还让她的日常回合从 chemistry 档 3 起有八分之一的机会用 `erotic` 语气。在 `"eros_first"` 里不写的键读作 `true` |
  | `hygienic` | `true` / `false` / 不写 | `showering`、`bathing`、`want_hot_spring` 与 `want_sauna` 在 `short` 内被抽到的概率是原来的三倍 / 三分之一；为 `false` 时她也从不提出一起洗澡（见[下文](#post-v2compsessionsession_idlife-choiceschoice_id)）。在 `"outbreak"` 里不写这个键读作 `true` |
  | `employed` | `"free"`、`"part_time"`（默认）、`"full_time"` | 她的一天有多少是工作：`temp_work`、`business_trip`，以及点名上级或客户的八种（`want_quarrel_superior`、`want_quarrel_client`、`scolded_by_superior`、`scolded_by_client`、`hit_superior`、`hit_client`、`got_hit_by_superior`、`got_hit_by_client`）在各自类别内被抽到的概率分别是原来的三分之一 / 一倍 / 三倍，`free` 的角色不会抽到 `want_to_quit_job`；其他值按 `part_time` 读。`full_time` 还表示有事业心：[`tones.focused`](model-config.zh.md#tones--聊天语气仅限-chat-任务) 大于 0 时，可以抽语气、不在上班、也没有插曲在进行的回合，有八分之一用 `focused` 语气回复，`avoidant` 也为 `true` 时是四分之一（见[上班时](life-events-needs.zh.md#上班时)） |
  | `outdoorsy` | `"outdoor"`、`"neutral"`（默认）、`"indoor"` | `outdoor`：户外种类在各自类别内被抽到的概率是原来的 3 倍，室内种类是三分之一；`indoor` 反过来。可能让她离线的种类算中性，不受影响；每种的场所见 [life-events-needs.zh.md](life-events-needs.zh.md#户外还是室内)。它也是她怎么对待户外组的一起做的动作，和喜好键一样掷：`outdoor` 读作 `love`，`indoor` 读作 `dislike`，排在动作自己的键后面（见[她爱什么、不爱什么](life-events-needs.zh.md#她爱什么不爱什么)）；其他值按 `neutral` 读 |
  | `moody` | `true` / `false` / 不写 | 十三种冲突类种类（`want_quarrel`、`want_quarrel_stranger`、`want_quarrel_superior`、`want_quarrel_client`、`scolded_by_stranger`、`scolded_by_superior`、`scolded_by_client`、`hit_stranger`、`hit_superior`、`hit_client`、`got_hit_by_stranger`、`got_hit_by_superior`、`got_hit_by_client`）在各自类别内被抽到的概率是原来的三倍 / 三分之一；`got_bumped` 是意外，不受影响；不是布尔值的按不写读。`tones.emotional` 打开时，`moody` 还和 `sentimental` 一起决定日常回复用 `emotional` 语气的频率（见 [`tones`](model-config.zh.md#tones--聊天语气仅限-chat-任务)） |
  | `setting` | `"modern"`（默认）以及另外八十三个，见[角色卡](eros-character/eros-character-v2.0.md#the-worlds)，或由其中几个组成的数组，最多五个地点、八个前提 | 她生活的世界，或她同时生活的几个世界（见下）。它只说她生活在哪一种背景里，不说更细的：没有哪个值是今天的某个国家或城市，具体的地方、学校或作品写在卡的 `backstory` 里。五十七个值是地点，每个属于五个大类之一（`modern`、`fantasy`、`scifi`、`cyber`、`nature`），大类带着它那些世界共有的那部分清单；每个世界有一份清单，列出三十三个绑定世界的种类里它有哪些（见[她的世界](life-events-needs.zh.md#她的世界)）；二十七个值是前提，单独写时读 `modern` 的清单，只有 `ancient`（`fantasy` 大类的基础清单加 `watching_show`）、`nature`（`nature` 大类的基础清单），以及 `uncanny_powers`、`crime_city` 和 `jianghu`（`modern` 的清单加 `fighting_together`）例外。她的世界没有的种类不管 `kinds` 或 `prefer_events` 怎么写都不会抽到；用户的 `fight_together`、`cycle_together`、`disco_together`、`hot_tub_together`、`view_house_together`、`high_speed_rail_together`、`internet_cafe_together` 和 `buy_car_together`，她的世界没有对应事件时她拒绝（见[上文](#post-compchatsession_idmessagestream)）。大类只由 `setting` 推出，不在请求和响应里。`"unclothed"` 从不抽 `strip`、`streaking`、`changing_clothes` 和 `saw_clothes`，每张图、每条回复里她都是 什么都没穿，用户的 `ask_wear`、`strip`、`ask_strip` 和送衣服的 `gift` 在判官之前被拒、不降档（见[没有衣服的世界](life-events-needs.zh.md#没有衣服的世界)）。`"battle_maidens"` 把为 `neutral` 或不写的 `naturism` 读作 `love`；`fighting_together` 或 `sparring_together` 进行期间，图和回复里她的穿着一行读作 `{那一行}，在战斗中被撕破了大半`（没有那一行时是 `衣服在战斗中被撕破了大半`）（见[美斗士的世界](life-events-needs.zh.md#美斗士的世界)）。另有一些世界各带一条规则（见[世界规则](life-events-needs.zh.md#世界规则)）：`"no_toilets"` 没有厕所，所以 `using_toilet` 从不被抽到，用户的 `toilet_together` 在判官之前被拒、不降档；`"undersea"` 没有天气，也没有海可看，所以 `raining`、`snowing`、`thundering` 和 `want_to_see_sea` 从不被抽到；`"no_firearms"` 以同样的方式拒收递来的 `gun`，`"atlantis"` 拒收递来的 `knife` 或 `gun`，也拒绝用户的 `fight_together`；`"outbreak"` 把不写的 `hygienic` 读作 `true`，`"boom_years"` 把 `loves_money` 读作 `true`（卡上写了 `false` 的除外），`"body_cult"` 把为 `neutral` 或不写的 `naturism` 读作 `love`，`"drinkers"` 把不写的 `alcoholic` 读作 `true`，`"eros_first"` 把不写的 `sex_addict` 读作 `true`，`"crime_city"` 把为 `neutral` 或不写的 `risky` 读作 `love`、把 `loves_stealing` 读作 `true`（卡上写了 `false` 的除外），`"jianghu"` 把 `loyal` 读作 `true`（卡上写了 `false` 的除外）；`"uncanny_powers"`、`"crime_city"` 和 `"jianghu"` 叠在哪个地点上都带来 `fighting_together`，她的世界里有 `"atlantis"` 时除外；`"no_underwear"`、`"no_outerwear"` 和 `"leaf_clothes"` 各给服装管家一行，并拒掉规矩不留的款式的 `ask_wear`；`"always_raining"` 让 `raining` 的权重变成 3 倍、从不抽 `snowing`，`"artists"` 让 `flash_of_inspiration` 和 `creating` 的权重变成 3 倍，`"no_contraception"` 让 `pregnancy_scare` 的权重变成 3 倍，并把每个 `sex_together` 按戴套收下。`nature` 大类的地点（`"steppe"`、`"seaside"`、`"remote_island"`、`"wild_west"`、`"drowned_world"`、`"frozen"`），以及叠在任何地点上的前提 `"nature"`，给服装管家一行，并给她的回复 prompt 加一句。其他值按 `modern` 读。数组写的是她同时生活的几个世界：engine 丢掉不认识的词、不是字符串的值和重复的词，按卡上的顺序留下前五个地点和前八个前提，两边分开数；只剩一个时和直接写那个词一样，一个都不剩时读作 `modern`。其中任何一个地点有某个绑定世界的种类，她就有；前提不添种类，只有 `uncanny_powers`、`crime_city` 和 `jianghu` 带来并肩作战；全是前提时，有 `ancient` 就是 `ancient` 的清单，没有 `ancient` 而有 `nature` 就是 `nature` 的，否则是 `modern` 的。里面有一条禁令（没有衣服、没有厕所、没有天气、没有热兵器、没有武器、穿衣规矩），就对全部成立；上面各个键的读法、权重、nature 大类的效果，以及 `"no_contraception"` 对 `sex_together` 的处理，里面有那个世界就成立（见[多个世界](life-events-needs.zh.md#多个世界)） |
  | `smoking`、`alcoholic`、`drug`、`coffee`、`gluttony`、`sugar`、`salty`、`spicy`、`hotpot`、`ice`、`milk_tea`、`cooking` | 各为 `true` / `false` / 不写 | 她抽不抽烟、喝不喝酒、用不用大麻、喝不喝咖啡、贪不贪吃、爱不爱吃甜、口味重不重咸、爱不爱吃辣、爱不爱吃火锅、爱不爱吃冰的、爱不爱喝奶茶、爱不爱下厨：为 `true` 的越多，她的 `indulgence` 回到 `high` 越快，进而给抽取加权；为 `false` 的键可能让她拒收递来的这样东西（`sugar` 对应 `dessert`；`ice` 对应 `ice_treat`；`milk_tea` 对应 `milk_tea`；`salty`、`spicy`、`cooking` 不对应任何物品），或拒绝对应的一起做的动作（`smoking` 对应 `smoke_together`、`drug` 对应 `smoke_weed_together`、`alcoholic` 对应 `drink_together`、`hotpot` 对应 `hotpot_together`、`gluttony` 对应 `treat_meal`、`ask_treat_meal`、`bbq_together` 和 `seafood_together`、`milk_tea` 对应 `treat_milk_tea` 和 `ask_treat_milk_tea`、`cooking` 对应 `cook_together`）（见[上文](#post-compchatsession_idmessagestream)）；`smoking`、`alcoholic`、`drug` 为 `true` 时她才会抽到 `smoking`、`drinking`、`smoking_weed`。在 `"drinkers"` 里不写的 `alcoholic` 读作 `true` |
  | `diet` | `true` / `false` / 不写 | `true`：她在节食，可能拒收递来的 `food`、`cuisine`、`dessert` 或 `ice_treat`，以及拒绝 `hotpot_together`、`treat_meal`、`ask_treat_meal`、`cook_together`、`bbq_together` 或 `seafood_together`（见[上文](#post-compchatsession_idmessagestream)）；饮品（包括 `milk_tea`）不受影响；它不是习惯，不影响 `indulgence` |
  | `dance`、`naturism`、`risky` | 各为 `"love"` / `"neutral"`（默认）/ `"dislike"` | 她怎么对待一支舞（`ask_dancing`、`dance_together`）、天然组的一起做的动作或 `underwear`（`underwear` 键为 `neutral` 时）、`towel`、`leaves`、`leaf`、`foam`、`naked_apron` 的 `ask_wear`，以及刺激组的一起做的动作、冲浪、玩帆板或水肺潜水（`sea_activities` 和 `outdoorsy` 都为 `neutral` 时）、`topless` 的 `ask_wear` 或 `bet`：`love` 时三次里有两次在判官之前就答应，`dislike` 时三次里有两次直接拒绝（见[上文](#post-compchatsession_idmessagestream)）；不戴套的 `sex_together` 也这样读 `risky`，和 `is_virgin` 合起来算；在 `"crime_city"` 里，`neutral` 或不写的 `risky` 读作 `love`；生活事件不读它们 |
  | `bet` | `"love"` / `"neutral"`（默认）/ `"dislike"` | 她怎么对待 `bet`、`play_mahjong` 和 `play_poker`，照上面那样掷；`neutral` 时打赌交给 `risky`，两种牌局什么都不掷。生活事件不读它 |
  | `underwear` | `"love"` / `"neutral"`（默认）/ `"dislike"` | 她怎么对待 `underwear` 或 `lingerie` 的 `ask_wear`，照上面那样掷；`neutral` 时 `underwear` 交给 `naturism`，`lingerie` 交给判官。在 `"no_underwear"` 里这两种请求在掷骰之前就被世界拒掉。生活事件不读它 |
  | `fighting`、`camping` | 各为 `"love"` / `"neutral"`（默认）/ `"dislike"` | 她怎么对待 `fight_together` 或 `spar_together`（`fighting`），以及 `camp_together`（`camping`），照上面那样掷；`fighting` 为 `neutral` 时并肩作战和切磋交给 `risky`，`camping` 为 `neutral` 时露营交给 `outdoorsy`。没有 `fighting_together` 的世界先拒掉 `fight_together`。生活事件不读它们 |
  | `decorum` | `"love"` / `"neutral"`（默认）/ `"dislike"` | 不影响任何种类的权重：`love` 让她在 `doing_makeup` 进行期间照常穿着，其他取值时她的穿着一行解开一半（见[化妆与换衣服](life-events-needs.zh.md#化妆与换衣服)） |
  | `reading` | `"love"` / `"neutral"`（默认）/ `"dislike"` | `love`：`reading` 在 `mid` 内被抽到的概率是原来的三倍；`dislike` 是三分之一 |
  | `narcissistic` | `true` / `false` / 不写 | `true`：`taking_selfie` 在 `short` 内被抽到的概率是原来的三倍 |
  | `fear_heat` | `true` / `false` / 不写 | `true`：`want_hot_spring` 与 `want_sauna` 在 `short` 内被抽到的概率是三分之一；用户请她蒸桑拿、泡温泉、晒日光浴或吃火锅，她也三次里拒绝两次（见[上文](#post-compchatsession_idmessagestream)） |
  | `gaming` | `"nintendo"`、`"microsoft"`、`"sony"`、`"arcade"`、`"retro"`、`"none"` / 不写 | 五个平台之一：`gaming` 在 `mid` 内被抽到的概率是原来的三倍；`none`：不管 `kinds` 或 `prefer_events` 怎么写，`gaming` 都不会被抽到。它也是她怎么对待 `internet_cafe_together`，照上面那样掷：五个平台读作 `love`，`none` 读作 `dislike`；其他值按不写读 |
  | `love_animal` | `"dog"`、`"cat"`、`"cow"`、`"sheep"`、`"chicken"`、`"bird"`、`"penguin"`、`"monkey"`、`"human"`、`"none"`、`"scare"` / 不写 | 前八个之一：`animal_encounter` 在 `short` 内被抽到的概率是原来的三倍，`bird` 时 `bird_encounter` 也是；`human`、`none` 和 `scare` 什么都不动，哪个取值都不排除这两个种类；其他值按不写读 |
  | `carsick` | `true` / `false` / 不写 | 不改任何种类的权重：`true` 时 `on_a_bus`、`on_a_taxi` 和 `on_a_carriage` 的提示末尾加上 你晕车了，有点难受。（见[交通工具](life-events-needs.zh.md#交通工具)） |
  | `fear_cold`、`loves_money` | `true` / `false` / 不写 | 生活事件不读它们：`fear_cold` 让她三次里两次拒绝和用户一起滑雪，并在陆地上光着身子时留着一件外套；`loves_money` 让她三次里两次在判官之前就收下 `tip` 或贵重物品，并三次里两次拒绝 `ask_treat_meal` 或 `ask_treat_milk_tea`（见[上文](#post-compchatsession_idmessagestream)）。在 `"boom_years"` 里 `loves_money` 读作 `true`，卡上写了 `false` 的除外 |
  | `lucky` | `true` / `false` / 不写 | `true`：三种倒霉事 `got_bumped`、`got_lost` 和 `missed_ride` 在 `short` 内被抽到的概率是三分之一；`false`：是原来的三倍；不是布尔值的按不写读 |
  | `loves_stealing` | `true` / `false` / 不写 | `true`：`police_encounter` 在 `short` 内被抽到的概率是原来的三倍，而且这样的事件每三次里有一次通过被捕那一掷，其余条件也满足时，她被捕并请用户保释她（见 [`bail_out`](#post-v2compsessionsession_idlife-choiceschoice_id)）；它还让她三次里两次在判官之前就答应 `commit_crime_together`，不管 `risky` 怎么写（见[上文](#post-compchatsession_idmessagestream)）。在 `"crime_city"` 里读作 `true`，除非卡上写了 `false` |
  | `sea_activities` | `"love"` / `"neutral"`（默认）/ `"dislike"` | `love`：`want_to_see_sea`、`on_a_boat` 和 `on_a_cruise` 在各自类别内被抽到的概率是原来的三倍；`dislike` 是三分之一。它也是她怎么对待 `surf_together`、`windsurf_together` 或 `scuba_dive_together`，照上面那样掷；`neutral` 时交给 `outdoorsy`，再交给 `risky` |
  | `water` | `"love"` / `"neutral"`（默认）/ `"dislike"` | `love`：`want_to_play_water` 和 `want_to_swim` 在 `short` 内被抽到的概率是原来的三倍；`dislike` 是三分之一。它也是她怎么对待 `swim_together`，照上面那样掷；`neutral` 时交给 `outdoorsy` |
  | `tv`、`radio` | 各为 `"love"` / `"neutral"`（默认）/ `"dislike"` | `love`：`watching_tv`（`tv`）或 `listening_to_radio`（`radio`）在 `short` 内被抽到的概率是原来的三倍；`dislike` 是三分之一 |
  | `jewelry` | `"love"` / `"neutral"`（默认）/ `"dislike"` | 她怎么对待递来的 `jewelry`、`necklace` 或 `gem`（排在 `loves_money` 前面），以及 `necklace` 或 `earrings` 的 `ask_wear_accessory`，照上面那样掷；`neutral` 时递来的东西交给 `loves_money`，配饰什么都不掷。生活事件不读它 |
  | `sentimental` | `true` / `false` / 不写 | `true`：`pondering_life` 在 `mid` 内被抽到的概率是原来的三倍；`tones.emotional` 打开时，日常回复用 `emotional` 语气的机会是三倍，和 `moody: true` 同时成立也只乘一次（见 [`tones`](model-config.zh.md#tones--聊天语气仅限-chat-任务)）；其他值什么都不做 |
  | `loyal` | `true` / `false` / 不写 | 没有事件的权重读它；`true` 且 `fighting` 为 `neutral` 时，她三次里两次在判官之前就答应 `fight_together`，不管 `risky` 怎么写（见[上文](#post-compchatsession_idmessagestream)）。在 `"jianghu"` 里读作 `true`，除非卡上写了 `false` |

  取值形状不对、种类未知，或种类不在 `mid` 里，一律忽略。偏好不会绕过任何门槛。
- **只要有符合条件的种类，抽取就一定得到一个事件。** 她的一天有多热闹，取决于调用方什么时候来要。

什么都没抽到时，响应是 `{"event": null, "message": null}`，不生成消息。否则是一次非流式生成，需要几秒：

```json
{"event": {"kind": "business_trip", "category": "trip", "offline": false, "started_at": "2026-10-15T12:00:00Z", "ends_at": "2026-10-16T12:00:00Z", "message_id": "…", "text": null, "beats_left": 0},
 "message": {"message_id": "…", "content": "要去外地出差一天，晚上再找你", "sent_at": "2026-10-15T12:00:00Z", "occasion": "event"}}
```

`message` 的形状与 `/open` 的开场白相同，`occasion` 为 `"event"`。`started_at` 即这条消息的 `sent_at`；
`ends_at` 是那一刻加上抽到的时长。背景进行期间抽到的插曲，从背景里讲出来（「出差途中遇到一只小猫」）。
`offline` 对离线类种类（见下）为 `true`，其他种类为 `false`。每个事件对象（这里和 `…/effects` 里的）还带 `text`：`custom_together` 的用户的话，或 `dancing_together`、`naked_dancing_together` 所指舞风的措辞，发出请求的那条消息还在时才有；其他种类、没有舞风的舞、以及那条消息没了之后为 `null`。用户的动作写下的任何一起做的动作的种类，`message_id` 都是发出请求的那条用户消息，讲出来的种类的 `message_id` 则是她自己的消息；在这样的事件的 `event_key` 下请求抽取，返回事件时 `message` 为 `null`。

**她的图。** 请求带 `image`、部署配了 `[tasks.chat_image_prompt_compose]` 时，抽到的 `taking_selfie` 或 `strip`
用一段文字加一张委托出去的图讲出来，跟聊天回合的 `reply_text_image` 一样。先写她的话；composer 再把这句话当作
最近场景的最后一行来读，所以图里画的就是她说的。没有用户消息要这张图，所以 composer 的「对方最新消息」槽位为空。
composer 会被告知这个事件是她此刻的状态（`[此刻状态]`），正在抽的这个也算，连同其他还在进行的事件一起。composer 失败时退回普通的人物肖像 prompt，跟聊天回合一样。响应多出 `image_request`，内容与
[`GET …/image-request`](#get-compchatsession_idmessagesmessage_idimage-request) 相同（base64 的 `composed_prompt`、
`image_ref: "face"`、`aspect_ratio`），按聊天回合的 `image_request` 帧去渲染。同一个 `event_key` 会再次返回它。
消息不带图、或它的合成 prompt 没有记录下来（审计写入是 fail-open 的）时，响应里没有这个字段。存下来的消息就是一条普通的
图片行：历史记录里标着 `image: true`。engine 这边，这条路由多一次串行的模型调用。

```json
{"event": {"kind": "taking_selfie", "category": "short", "offline": false, "started_at": "2026-10-26T09:00:00Z", "ends_at": "2026-10-26T09:30:00Z", "message_id": "…", "text": null, "beats_left": 0},
 "message": {"message_id": "…", "content": "刚在海边拍的，好看吗", "sent_at": "2026-10-26T09:00:00Z", "occasion": "event"},
 "image_request": {"message_id": "…", "composed_prompt": "<base64>", "image_ref": "face", "aspect_ratio": "3:4"}}
```

**说成请求的突然很想要。** 她在经期里，或在[她的排卵日](life-events-needs.zh.md#她的排卵日)里时，抽到的 `sudden_desire` 可能变成她约用户上床：
这时她的消息是为了[出气](life-events-needs.zh.md#出气)提出的 `sleep_together` [生活选择](#post-v2compsessionsession_idlife-choiceschoice_id)，条件见那里。
`event` 是 `sudden_desire`，`message.occasion` 是 `"life_choice"`，这条消息在历史里和任何请求一样带 `life_choice` 回执，客户端照请求来画。
它按这一对的回复最近记下的 scope 生成，不看请求带的，也不用 `outfit`。

事件在她开口之前就写下，时间是调用的那一刻，它的行不指向任何消息。第一次的响应里，`message_id` 是这个请求的 id；用同一个 `event_key` 再调，
返回的事件 `message_id` 和 `message` 都是 `null`。生成失败、回复为空，或她的另一个请求、两人关系状态的变化先落库时，事件留下，她什么都不说。失败时返回上游错误，
其余情形返回事件和 `message: null`。

**离线类。** `away_from_phone`、`busy`、`in_battle`、`napping`、`bros_gathering`、`sis_gathering`、`having_sex`，以及女性角色的
`out_shopping` 持续期间，角色联系不上；对其他角色，`out_shopping` 是一件普通的插曲（`"offline": false`，每一档都讲出来），
她照常回复。两个聚会的存在，是为了让她有自己的生活，不围着用户转。`busy`、`in_battle` 和女性角色的 `out_shopping`
在 intimacy 档 2 及以上会用一条消息讲出来。其他情况，以及 `away_from_phone`、`napping` 和两个聚会的所有情况，
都不生成任何东西：响应里带着事件，`"message": null`、`"message_id": null`，`started_at` 是调用的那一刻。`taken_away` 这条路由从不抽取，它对所有角色也是离线：
用户拒绝她的 [`bail_out`](#post-v2compsessionsession_idlife-choiceschoice_id) 时开始。

```json
{"event": {"kind": "napping", "category": "mid", "offline": true, "started_at": "2026-10-15T15:00:00Z", "ends_at": "2026-10-15T18:00:00Z", "message_id": null, "text": null, "beats_left": 0},
 "message": null}
```

它们持续期间，角色任何一个 session 里的每一轮文字消息都会被 ghost，不经过判官，也不计入 ghost 连续次数，
`/open` 返回 `null`。已经讲出来的 `busy`、`in_battle` 或 `out_shopping` 同样让轮次沉默。
带用户 `action` 的轮次（任何 `type`：`give`、`gift`、`tip`、`kiss`、`hug`、`touch`、`lick`、`french_kiss`、`hug_from_behind`、`tease`、`pat`、`wink`、`blink`、`ask_massage`、`ask_dancing`、`photo`、`strip`、`ask_strip`、`ask_wear`、`ask_wear_accessory`、`shower_together`、`bath_together`、`body_wash_together`、`hot_tub_together`、`sauna_together`、`toilet_together`、`smoke_together`、`fall_asleep_together`、`sex_together`、`walk_together`、`smoke_weed_together`、`jog_together`、`yoga_together`、`stargaze_together`、`ride_horse_together`、`streak_together`、`drink_together`、`hot_spring_together`、`fight_together`、`workout_together`、`swim_together`、`scuba_dive_together`、`surf_together`、`windsurf_together`、`cycle_together`、`hike_together`、`ski_together`、`dance_together`、`adventure_together`、`play_with_fire_together`、`sing_together`、`free_dive_together`、`commit_crime_together`、`fish_together`、`ride_horse_naked_together`、`yoga_naked_together`、`hike_naked_together`、`hot_spring_naked_together`、`dance_naked_together`、`massage_together`、`massage_naked_together`、`disco_together`、`rock_climb_together`、`mushroom_together`、`sunbathe_together`、`view_house_together`、`hotpot_together`、`high_speed_rail_together`、`treat_meal`、`treat_milk_tea`、`ask_treat_meal`、`ask_treat_milk_tea`、`cook_together`、`spar_together`、`buy_car_together`、`camp_together`、`bbq_together`、`hunt_together`、`farm_together`、`catch_fish_together`、`catch_fish_naked_together`、`seafood_together`、`internet_cafe_together`、`custom_together`、`propose`、`break_up`、`bluff`、`threaten`、`trick`、`challenge`、`bet`、`play_mahjong`、`play_poker`、`challenge_cooking`、`date`、`custom`）或 `image.force = true` 是例外：
它走正常路径并得到回复，因为动作在语义上是线下互动，用不着手机，强制出图的轮次永远是 `reply_image`。
这段关系的 [goodwill](affinity-model.zh.md#goodwill) 高于 0 时，文字轮次也可能照样得到回复：engine 掷一次，以 `0.5 × goodwill` 的概率放行，放行的轮次走正常路径。
角色只在 ghost 保护允许的地方才会这样沉默：部署的 ghosting 开关关闭（`ghosting = false`）时不会抽到任何离线类种类，已经在进行的一段也不再让轮次沉默，
用户消息不足 10 条的会话里也不会抽到；调用方完全不想要它们，就在 `kinds` 里不写。这样被 ghost 的消息没有回执（她没有看到它），
角色解释之后它依然没有回执。事件结束后，在用户消息被 ghost 过的会话里，角色的下一条消息——回复、`/open` 开场白或事件消息——
会按这一种的说法解释：她小睡了一会儿、在忙、在打一场硬仗、在逛街、在兄弟或姐妹的聚会上、在做爱、被带走了，或没看手机，对方那时发来的消息她现在才看到。
`busy`、`in_battle` 或 `out_shopping` 开始时讲的那条消息不算解释：它写在事件结束之前。她在那里写过一条带文字的消息之后，这件事就了结了；只有图的回复不算。机制见
[ghost-mechanics.zh.md](ghost-mechanics.zh.md#engine-强制的-ghost)。

**虚惊一场。** `period_scare` 与 `pregnancy_scare` 讲出来的就是这场惊吓本身，用角色自己的口吻。
它持续期间，判官和回复的上下文里都没有任何一处说它是假的。虚惊进行期间，events 和 effects 路由照样返回它的 `kind`（`period_scare`、`pregnancy_scare`），怎么显示由客户端决定；直接显示种类名等于提前告诉用户这是一场虚惊。
`period_scare` 持续数天，不算插曲：它进行期间别的插曲照样会抽到，`…/effects` 把它作为 `cycle_event` 返回，而不是 `event`。
结束之后，她在讲出它的那个会话里的下一条消息——
回复、`/open` 开场白或事件消息——会说这是虚惊一场。她在那里写过一条带文字的消息之后，这件事就了结了；只有图的回复不算。她的其他会话不会带上它。

- **按会话加 `event_key` 幂等。** 重复调用返回同一个事件和同一条消息，不再抽取，也不再生成。第一次调用还在生成时到达的重复调用，可能再生成一次，但只会写入一个事件，两次调用都返回它。返回空值的调用什么都没写，同一个 key 再调仍可能抽到。
- **与普通回复一样落库：** 这条消息是一条普通的 assistant 行（`assistant_action_type = 'proactive'`，
  没有 `user_message_id`），在调用 `POST /comp/chat/{session_id}/read` 之前都是未读。
  Realtime 和两个 history 路由都能看到。事件本身是 `engine.persona_events` 的一行。
- **竞态时用户不优先：** 事件生成期间落进会话的用户消息不会让事件作废：不论用户有没有开口，它都已经发生。
- **与开场白的关系：** 事件消息算作会话里有人说过话，所以同一个当地日期里，事件消息之后不会再有生日或节日开场白。
  事件消息落库时，正在生成的开场白让路，返回 `null`。
- **持续期间：** 判官的上下文带一行 `[近期事件]`，回复的 `[now]` 块带一行 `- 正在经历：…`，
  各自列出正在进行的背景、她的经期或月经推迟，以及插曲；`/open` 开场白同样带 `- 正在经历：…` 这一行。`GET …/effects` 都会列出。
  一段离线类事件结束之后（在被它 ghost 过消息的会话里），或一场虚惊结束之后（在讲出它的那个会话里），`[近期事件]` 行多出一项，回复多出一行 `- 刚才：…`，直到她在那里写过一次为止（一条带文字的消息；
  见 [model-config.zh.md](model-config.zh.md#taskspde_decision--opt-in-llm-pde-判断器)）。
- **错误：** `event_key` 格式不对返回 `400`，`code: "invalid_payload"`；未知的 `kind`，或 `taking_space`、`fell_out`、`traveling_together`、`bathing_together`、`on_a_date`、`showering_together`、`sauna_together`、`formal_dinner_together` 或其余一起做的动作写入的种类，返回 `422`。会话检查与 `/open` 相同
  （`403`、`404`，语音或群会话、约会子会话 `409`），达到单用户并发上限 `429`。BYOC 实例的会话返回 `400 byoc_unsupported`。
  生成失败时返回与图片接口相同的上游错误，不写入任何内容。
  回复为空时不写入任何内容，返回空值。两种情况下，她正要说成请求的 `sudden_desire` 都留着（见上）。
- **流式：** 先给事件，再边生成边给她的消息：见
  [`/open`、`/events`、`/life-choices` 的流式响应](#openeventslife-choices-的流式响应)。

### `GET /v2/comp/session/{session_id}/effects`

角色因被接受的 give 而带着的余效、她的需求和情绪、她的睡眠和正在经历的事件，即此刻发一句文字消息时会带上的状态：供打开会话的页面和收不到帧的异步调用方使用。接受消耗品的那一回合刚结束，这个路由就已列出它的第 1 步，而那一回合的 `body_state` 帧里还没有它：帧描述刚写成的那句回复，路由描述角色此刻的样子。`needs` 是她的需求和情绪此刻的档位（与 `body_state` 帧里的十个键相同），在她的第一个回合之前、或没有配置 LLM 判官时为 `null`。`sleep` 是她夜里的睡眠，`{"asleep", "until"}`，不睡觉的角色为 `null`（见下）。`event` 是此刻正在进行的插曲，`background_event` 是此刻正在进行的背景，即出行或生病，或者一件退到后面的[中景](life-events-needs.zh.md#中景)事件：`temp_work`、`watching_show`、`want_to_go_out`、`want_to_go_home` 或 `breakup`，它给后来的事让出了前景，自己还在进行，`category` 仍是 `mid`（形状都与 events 路由一致），没有时各为 `null`。事件上的 `beats_left` 是它的[剧本](life-events-needs.zh.md#事件的剧本)还剩几拍没演，没有剧本时为 `0`。剧本在事件开始之后才写，所以 events 路由的响应里它是 `0`，过一会儿再读这条路由。剧本写好不计入 `changes_at`。正在进行的离线类事件和其他插曲一样，作为 `event` 返回，带 `"offline": true`。一起做的动作的[冷却期](life-events-needs.zh.md#一起做的动作的冷却期)期间 `event` 是 `null`：两人在做什么由对话来说，这个路由不列。`cycle_event` 是此刻正在进行的经期或月经推迟（`period_scare`），形状相同，带 `"offline": false`，没有时为 `null`；周期推导出的经期 `"message_id": null`。她的经期从不作为 `background_event` 返回（见[她的周期](life-events-needs.zh.md#她的周期)）。

`changes_at` 是在没有新回合、没有新事件的前提下，这份响应最早会变的时刻：取 `needs` 里某一档下一次变化的时刻、`sleep.until`、`event`、`background_event` 或 `cycle_event` 的 `ends_at`，以及她下一次月经开始的时刻，其中最早的一个。档位下一次变化的时刻从 `as_of` 起每 15 分钟一步往后找，最多找 72 小时。不会自己变化时为 `null`。余效只随回合推进，不计入；冷却期的结束也不计入，不过在那之前不会抽到事件。`as_of` 是服务器计算这份响应的时刻，也就是推算需求和 `changes_at` 所用的那个时刻。缓存这份响应的客户端在每个回合之后、每次事件抽取之后，以及自收到响应起经过 `changes_at - as_of` 这段时长之后重新读取：按时长而不是按绝对时刻，设备时钟快慢就无所谓了。

**睡眠。** 角色卡的 `art_metadata.timezone` 是合法 IANA 时区的角色，每天按这只钟睡六个小时：01:00 到 07:00，`art_metadata.chronotype` 为 `"nightowl"` 时是 04:00 到 10:00。在这几个小时里，她任何一个 session 都已有 30 分钟没有用户消息发来、又没有正在进行的插曲或冷却期时，她就睡着了；背景（出行、生病）不会让她醒着。`asleep` 是她此刻是否睡着。`until` 是在没有新情况的前提下这一点改变的时刻：睡着时是她醒来的时刻；醒着时是她入睡的时刻，即这几个小时里安静满半小时或插曲结束的那一刻，否则是她下一晚开始的时刻。睡眠不是离线类事件，从不作为 `event` 出现：她睡着时发来的 1:1 文字消息会把她叫醒，并得到回复。`sleep` 不依赖 LLM 判官。卡上没有合法 `timezone` 的角色不睡觉（请求的 `user_timezone` 不能代替它），`sleep` 为 `null`；BYOC 会话也是 `null`，这条路由读不到它的卡。

```json
{"effects": [{"item": "alcohol", "name": "威士忌", "quantity": 3, "level": 2, "phase": "rising", "step": 2, "steps": 3}],
 "needs": {"social": "high", "emotional": "mid", "outing": "high", "indulgence": "mid",
           "anxiety": "low", "dejection": "low", "irritability": "mid", "fear": "low", "elation": "low", "play": "low"},
 "sleep": {"asleep": false, "until": "2026-10-16T17:00:00Z"},
 "event": null,
 "background_event": {"kind": "short_trip", "category": "trip", "offline": false, "started_at": "2026-10-15T08:00:00Z", "ends_at": "2026-10-17T08:00:00Z", "message_id": "…", "text": null, "beats_left": 0},
 "cycle_event": {"kind": "period", "category": "body", "offline": false, "started_at": "2026-10-16T09:00:00Z", "ends_at": "2026-10-19T09:00:00Z", "message_id": null, "text": null, "beats_left": 0},
 "as_of": "2026-10-16T13:00:00Z",
 "changes_at": "2026-10-16T14:00:00Z"}
```

`activity` 是角色的[约会](activities.zh.md)，在约会 `ongoing`，或已 `ended` 而还没结算时出现，她的任一 1:1 文字会话上都有：形状与流里的 `final.activity` 相同，`status` 按响应时刻算；约会的回合发到 `sub_session_id`。其余时候省略。约会进行期间，`event` 就是它的 `on_a_date` 插曲。

没有余效时 `effects` 为 `[]`。错误同 `/open`：`404 session_not_found`、`403 session_forbidden`，语音或群 session、约会子会话为 `409 wrong_channel`。

### `POST /v2/comp/session/{session_id}/life-choices/{choice_id}`

回答她提出的一次生活选择。她用一条主动消息（`metadata.proactive = "life_choice"`）向用户提出一个选择，
这个 session 随之带着一次待回答的选择，有效期 24 小时；她在与该用户的所有 session 里同一时间最多只有一个这样的选择待回答。
用户可以在这里回答、用文字回复，或者什么都不说。选择共有十三种：

| `kind` | 她提出 | 何时 |
|---|---|---|
| `confess` | 问用户愿不愿意和她在一起 | 这一对在浪漫上相容（见下），状态是 `none`、`ex`、`partner` 或 `peer`，chemistry 领先且在第 3 档或以上，且最新的 3 个被判官评过的回合 warmth 都高于 0.7（`art_metadata.avoidant` 为 `true` 的角色是 5 个，为 `false` 的是 2 个） |
| `partner_up` | 提出和用户结成伙伴 | 状态是 `none`、`ex` 或 `peer`，bond 领先且在第 3 档或以上，且最新的 3 个被判官评过的回合 patience 都高于 0.7（按 `avoidant` 为 5 或 2 个，和 `confess` 一样）。不读这一对的 scope |
| `propose` | 向用户求婚 | 这一对在浪漫上相容，状态是 `dating`、`fwb` 或 `situationship`，chemistry 和 bond 都在第 4 档或以上，且最新的 8 个被判官评过的回合里至少 5 个 warmth 和 patience 都高于 0.7（按 `avoidant` 为 7 或 3 个，和 `confess` 一样） |
| `break_up` | 提出分手 | 正在冷战，状态可分手（`dating`、`partner`、`fwb`、`situationship`、`engaged`），且最新的 3 个被判官评过的回合都在判官的最低耐心档。不读这一对的 scope |
| `sleep_together` | 问用户愿不愿意和她上床 | 这一对在浪漫上相容，状态是 `dating`、`engaged`、`fwb` 或 `situationship`，或 chemistry 在第 4 档或以上的 `partner`，chemistry 在第 3 档或以上，最新的 3 个被判官评过的回合 warmth 和 patience 都高于 0.7，她不在经期里，没有在水里的种类的冷却期或 `having_sex_together` 正在进行（见[上床与求婚](#post-compchatsession_idmessagestream)），且 `play` 或 `elation` 为 `high`。有事让她不痛快时，她也可能提出，条件另有一套，不读关系状态，也不读温暖的回合；[事件路由](#post-v2compsessionsession_idevents)在她的经期或排卵日里抽到 `sudden_desire` 时，她也可能用它来代替（见[出气](life-events-needs.zh.md#出气)） |
| `fall_asleep_together` | 问用户愿不愿意和她躺在一起睡觉 | 同 `sleep_together`，状态是 `none`、`peer` 或 `ex`，或 chemistry 在第 3 档的 `partner`，经期里、在水里或在床上时也照样提出；并且只在她卡上时钟的睡眠时段开始前一小时到开始后一小时之间：00:00 到 02:00，`art_metadata.chronotype` 为 `nightowl` 时 03:00 到 05:00。卡上没有合法的 `art_metadata.timezone` 时从不提出 |
| `travel_together` | 提议一起去旅行 | bond 在第 3 档或以上，最新的 3 个被判官评过的回合 warmth 和 patience 都高于 0.7，没有背景事件在进行（她的经期不算），且 `outing` 为 `high`。不读这一对的 scope |
| `bathe_together` | 问用户愿不愿意和她一起洗澡 | 一起上床之后：这一对在浪漫上相容，`art_metadata.hygienic` 不为 `false`，角色最新的 `having_sex_together` 写在这个 session 里，开始于至少 20 分钟之前，按存下的 `ends_at` 结束不超过 2 小时，它开始以来没有开始过 `showering`、`bathing` 或在水里的种类，正在进行的是这个事件或什么都没有（也没有冷却期），它开始以来她在角色的任何 session 里都没提过 `bathe_together`，她不在经期里，且 `elation` 为 `mid` 或 `high`、负面情绪都不在 `mid` 或 `high`。不读档位，也不数被判官评过的回合 |
| `body_wash_together`、`hot_tub_together` | 问用户愿不愿意让正在一起洗的澡更进一步：用自己的身体帮彼此搓洗，或换到按摩浴缸里 | 正在进行的冷却期是用户在这个 session 里答应她的 `bathe_together` 写下的 `showering_together`（提 `body_wash_together`）或 `bathing_together`（提 `hot_tub_together`），这一对在浪漫上相容，她的世界有那一种（泡泡浴每个世界都有，按摩浴缸要能蹦迪的世界），由那个事件的 id 定下的一掷低于这段关系的 [goodwill](affinity-model.zh.md#goodwill)，所以 goodwill 就是那一掷允许提议的概率，在 `0` 及以下从不允许，那段冷却期还在进行时有一个被判官评过的回合结束，且那个事件开始以来她在角色的任何 session 里都没提过这一种。不读档位，不数被判官评过的回合，也不读她的状态 |
| `formal_dinner` | 约用户一起吃正式大餐 | 这一对在浪漫上相容，chemistry 在第 3 档或以上，最新的 3 个被判官评过的回合 warmth 和 patience 都高于 0.7，她卡上的时钟在 17:00 到 21:00 之间（卡上没有合法的 `art_metadata.timezone` 时从不提出），没有一起做的事件或冷却期正在进行，除 `traveling_together` 外没有背景事件在进行（她的经期不算），且 `elation` 为 `high` |
| `eat_together` | 约用户一起吃饭 | bond 在第 2 档或以上，最新的 7 个被判官评过的回合里至少 3 个 warmth 达到 0.45，她卡上的时钟在 11:00 到 14:00 或 17:00 到 21:00 之间（同 `formal_dinner`），挡住她的事件同 `formal_dinner`，两人最近 4 小时内没有开始过一起吃的一顿饭（`eating_together`、`formal_dinner_together`、`eating_hotpot_together`、`barbecuing_together`、`eating_seafood_together` 或 `cooking_together`，角色的任何 session 都算，不论是谁提的），且她想要：`social` 为 `high`，或 `art_metadata.gluttony` 或 `cooking` 为 `true` 且 `indulgence` 为 `high`。不读这一对的 scope |
| `bail_out` | 问用户愿不愿意保释她 | 她的 `art_metadata.loves_stealing` 读作 `true`（在 `crime_city` 里是除 `false` 外的任何取值），角色最新的一次 `police_encounter` 开始于一小时以内，那次事件属于以被捕收场的三分之一（由事件的 id 定死），那次事件开始之后她在角色的任何一个 session 里都还没提过，没有一起做的事件或冷却期正在进行，背景也不是 `traveling_together`，而且部署开着 ghosting（`[tasks.pde_decision].ghosting`）：拒绝意味着十二个小时的沉默。它不要求档位、scope，也不要求被判官评过的回合数，冷战期间也会提 |

`confess`、`partner_up`、`propose` 和 `break_up` 挪动这一对的[关系状态](affinity-model.zh.md#关系状态)，每个好感度快照都以 `relationship_status` 报告它。
领先的线是档位较高的那条；档位相同时看分数。冷战期间她除了 `break_up`、`bail_out` 和为了[出气](life-events-needs.zh.md#出气)的 `sleep_together` 什么都不提。

**她想要什么。** 有六种还读她的需求和情绪，也就是 `body_state` 帧上 `needs` 的那些水平：`eat_together`、`formal_dinner`、
`travel_together`、`sleep_together`、`fall_asleep_together` 和 `bathe_together`，条件见上表。`anxiety`、`dejection`、`irritability`
或 `fear` 为 `high` 时，前五种都不提。`social` 读的是这一串消息（用户发给她的消息，每条距上一条不到 30 分钟）第一条到来时她的样子，
其余每一项读的是这一回合留下的状态。没有 LLM 判官就没有状态，这些条件都算满足；时钟、她的就寝时间和一起上床照样适用。
有判官时，读不到存下的状态的回合这六种都不提，所以角色最初的那一串消息里一种都不会提。她卡上的时钟只读 `art_metadata.timezone`：
请求的 `user_timezone` 不能顶替它。规则见[她想要什么](life-events-needs.zh.md#她什么时候提出)。

数回合的种类，只数该 session 连续起算点之后的、被判官评过的回合：她最新的请求、它的回答，以及最近一次状态或冷战的变化。`bail_out`、`bathe_together`、`body_wash_together` 和 `hot_tub_together` 不数回合，为了出气的 `sleep_together` 也不数。每一种都在被判官评过的回合之后检查；最后这种还可以来自事件路由。有背景在进行而她的前景是 `temp_work` 时，被接受后会写入与用户一起的事件的请求都等着：`sleep_together`、`fall_asleep_together`、`bathe_together`、`body_wash_together`、`hot_tub_together`、`eat_together` 和 `formal_dinner`（见[中景](life-events-needs.zh.md#中景)）。她的[约会](activities.zh.md)进行期间、以及 `taken_away` 期间，她什么都不提；夜里被消息叫醒的回合（把她叫醒的那条，以及在她睡觉的那几个小时里跟在它后面、每条与前一条相隔不到 30 分钟的那些）除了为了出气的 `sleep_together` 也什么都不提，
约会自己的回合也从来不是被判官评过的回合。她同一时间只有一个请求待回答，所以一轮里有几种同时满足时，顺序是 `bail_out`、`break_up`、为了出气的 `sleep_together`、`confess`、`partner_up`，
然后 `propose` 或她的同睡请求（`propose` 优先），然后 `bathe_together`，然后 `body_wash_together` 或 `hot_tub_together`，然后 `formal_dinner`，然后 `travel_together`，最后 `eat_together`。

- `confess` 和 `partner_up` 在该 session 最近一次状态变化之后、以及这种请求上一次被回答（接受、拒绝或不理会）之后，等 14 天。
- `propose` 在被接受或不理会之后等 14 天；被拒绝或过期的，等出现新的连续后会再次提出。
- `break_up` 等出现新的连续后会再次提出。
- 在一个 session 里被用户接受或不理会过的 `fall_asleep_together`，在那里不会再次提出；她在那里或它的约会里答应过用户自己提的之后也不会。
  `sleep_together` 也这样有了结果，用户自己的 `sex_together` 同样算，但之后更亲近了的一对还可能再被问一次（见[哪种回答让哪种请求有结果](life-events-needs.zh.md#浪漫选择)）。
  被拒绝或过期的，等出现新的连续后会再次提出。为了出气的，回合之后提的 3 天内最多一次；事件路由上提的不受这个限制，但算作一次。
- `travel_together` 在被接受或不理会之后 14 天内不再提出；被拒绝或过期的，等出现新的连续后会再次提出。
- `bathe_together` 在一个 session 里被接受或不理会之后，7 天内那个 session 里不再提出；同一个 `having_sex_together` 也从不提第二次，这一条不管是角色的哪个 session 提的、那次请求后来怎样。
- `body_wash_together` 和 `hot_tub_together` 每次淋浴或泡澡只提一次，不管那次请求后来怎样，没有自己的冷却。
- `formal_dinner` 在任何一种回答（接受、拒绝或不理会）之后 14 天内不再提出，`eat_together` 3 天内不再提出；过期的，等出现新的连续后会再次提出。
- 已经为某次 `police_encounter` 提过 `bail_out`，就不再为它提，她的所有 session 合起来算，不管那次请求后来怎样。

她怎么提出、什么时候提出、每条路各付什么代价，见 [生活选择](life-events-needs.zh.md#生活选择)、[冷战](life-events-needs.zh.md#冷战)、
[浪漫选择](life-events-needs.zh.md#浪漫选择)、[一起去旅行](life-events-needs.zh.md#一起去旅行)、[一起洗澡](life-events-needs.zh.md#一起洗澡)、[她提议更进一步](life-events-needs.zh.md#她提议更进一步)、[一起吃饭或吃正式大餐](life-events-needs.zh.md#一起吃饭或吃正式大餐)和[被捕](life-events-needs.zh.md#被捕)。

**浪漫相容。** 只有调用方的 scope 标明为浪漫上相容的一对，她才会提出 `confess`、`propose`、`sleep_together`、`fall_asleep_together`、`bathe_together`、`body_wash_together`、`hot_tub_together` 或 `formal_dinner`：
`affinity_scope` 里至少有 trust、intrigue、patience 之一（`"chemistry"`、`"full"`、`"bond_and_chemistry"`，或点名了这三者之一的轴数组），
`memory_scope` 是什么都不影响。默认的 `"bond"` 永远不满足。
engine 读的是这个 session 里最新一条同时记录了 `memory_scope` 和 `affinity_scope` 的 assistant 回复上的 scope，她自己的生活选择消息不算；
没有这样的回复，或值解析不了，这一对就不相容。调用方在自己的回合里发来满足这条判据的 scope，这一对就有了资格。已经到达的状态，不会因为 scope 变了而撤回。
engine 不接收也不保存用户的性别或性取向。

客户端从
[`GET /bff/v1/comp/affinity/{session_id}/event`](#get-bffv1compaffinitysession_idevent)
的 `life_choice` 字段得知这次选择，字段里有选择的 `id`、`kind` 和它接受的回答。请求落在触发它的那一轮之后几秒，所以那一轮放行的 delta
通常赶不上它：**历史里某一行带 `occasion: "life_choice"` 时，应当重新拉一次 delta**（两个历史路由都把这一行的
`metadata.proactive` 作为 `occasion` 给出）。两个历史路由里她那条请求所在的行，还带一个
[`life_choice` 回执](#get-compchatsession_idhistorylimit20offset0)，说明这次选择现在处于什么状态、最后怎么收场。没有适配的客户端什么都不会损失：
它把请求当成一条普通消息显示，用户用文字回复，走的就是下面的“不理会”那条路。

```json
{
  "response": "accept",
  "user_timezone": "Asia/Taipei",
  "tier": "gold"
}
```

| 字段 | 规则 |
|---|---|
| `response` | 必填：`"accept"` 或 `"decline"`；其他取值返回 `422` |
| `user_timezone`、`user_country`、`user_region`、`tier`、`prompt_traits`、`memory_scope`、`affinity_scope`、`audit` | 与 `/open` 相同，用于生成她的回应。她那条请求本身用的是这一对的回复记录下来的 scope（没有记录时按浪漫相容处理）。engine 在两次调用之间不保存任何东西 |
| `image` | 选填：事件路由的 `{"style", "style_text", "aspect_ratio", "prompt_variant"}`（见[事件](#post-v2compsessionsession_idevents)）。表示调用方能处理图：部署配了 `[tasks.chat_image_prompt_compose]` 时，她对被接受的 `bathe_together`、`body_wash_together` 或 `hot_tub_together` 的回应会带上她的图（见下）。不论哪一种、哪种回答，都在写入任何东西之前校验：不支持的 `aspect_ratio` 或过长的 `style_text` 返回 `422`。不带，或没有 composer：只有文字。其他种类和拒绝都不用它 |

只服务 1:1 文字 session。一个事务里完成回答并付清代价：接受让选择变为 `accepted`，拒绝变为 `declined`。回答带来什么，取决于 `kind`：

| `kind` | `accept` | `decline` |
|---|---|---|
| `confess` | 状态挪动：`none` 或 `ex` 变为 `dating`，`partner` 变为 `fwb`，`peer` 变为 `situationship`；正在进行的插曲结束 | 状态不变；chemistry 降一档 |
| `partner_up` | 状态变为 `partner`；正在进行的插曲结束 | 状态变为 `peer`；什么都不降 |
| `propose` | 状态变为 `engaged`；正在进行的插曲结束 | 状态不变；bond 和 chemistry 各降一档 |
| `break_up` | 状态变为 `ex`，冷战结束，chemistry 线落进第 −1 档：chemistry 分数在 `0` 及以上时，`intimacy` 和 `tension` 都设为 `−0.075`；已经在 `0` 以下的保持原样，bond 不动。进行中的亲密插曲在 chemistry 档位下降时结束 | 状态不变，冷战继续，已经结束的话重新开始；什么都不降 |
| `sleep_together` | 一段 `having_sex_together` 插曲从此刻开始，持续 30 分钟，和用户的 `sex_together` 被接受时一样；正在进行的插曲结束 | chemistry 降一档；为了[出气](life-events-needs.zh.md#出气)提的不降 |
| `fall_asleep_together` | 一段 `asleep_together` 插曲从此刻开始，持续 1 到 4 小时，和用户的 `fall_asleep_together` 被接受时一样；她照常回复，正在进行的插曲结束 | chemistry 降一档 |
| `travel_together` | 一段 `traveling_together` 背景从此刻开始，持续 48 到 72 小时；她照常回复，正在进行的插曲结束 | 别的都不变 |
| `bathe_together` | 一段 `showering_together` 或 `bathing_together` 冷却期（两者机会均等）从此刻开始，持续 30 分钟；她照常回复，正在进行的插曲结束 | 别的都不变 |
| `body_wash_together`、`hot_tub_together` | 对应的 `body_washing_together` 或 `hot_tub_together` 冷却期从此刻开始，持续 30 分钟，不论那次淋浴或泡澡是否还在进行；她照常回复，正在进行的插曲或冷却期结束，那次淋浴或泡澡也算 | 什么都不变：正在进行的事保持原样 |
| `formal_dinner` | 一段 `formal_dinner_together` 冷却期从此刻开始，持续 30 分钟；她照常回复，正在进行的插曲结束 | 别的都不变 |
| `eat_together` | 一段 `eating_together` 冷却期从此刻开始，持续 30 分钟；她照常回复，正在进行的插曲结束 | 别的都不变 |
| `bail_out` | 她被保释出来：正在进行的插曲结束，不开始任何事件 | 一段 `taken_away` 插曲从此刻开始，持续 12 小时，正在进行的插曲结束；期间她离线，也不向用户提出别的选择。不降档 |

除 `break_up` 外（见[分手的代价](affinity-model.zh.md#分手的代价)），接受没有代价，背景照旧。表里「正在进行的插曲结束」不包括让得开的[中景](life-events-needs.zh.md#中景)事件：没有背景在进行时，`temp_work`、`watching_show`、`want_to_go_out`、`want_to_go_home` 或 `breakup` 不结束：写入的是插曲或冷却期时它退到后面，写入的是 `traveling_together` 时它回到前景；`confess`、`partner_up`、`propose` 和 `bail_out` 的接受从不结束 `temp_work`。用户改为打字（不理会）或放了 24 小时（过期），不论哪种都没有代价，什么都不变：没被回答的 `bail_out` 不会让她被带走。

然后她用一条主动消息回应，与普通回复一样落库并返回：她对用户答“好”或“不”的回应。生成时用的是这次请求带的 scope。

```json
{"status": "accepted",
 "message": {"message_id": "…", "content": "真的吗？那我们以后就是男女朋友了。", "sent_at": "2026-11-24T12:00:00Z", "occasion": "life_choice"},
 "affinity": {"bond_tier": 3, "chem_tier": 4, "bond_label": "close_friend", "chemistry_label": "lover", "relationship_status": "dating", "cold_war": false, "composed_relation": "fond_close_sweetheart", "…": "…"},
 "event": null}
```

`status` 为 `accepted` 或 `declined`。`affinity` 是回答之后的关系，形状同
[`GET /bff/v1/comp/affinity/{session_id}`](#get-bffv1compaffinitysession_id) 里的 `affinity`：会降档的拒绝之后、被接受的 `break_up` 之后是降档后的，
`confess`、`partner_up`、`propose` 或 `break_up` 的回答挪动了什么，都体现在 `relationship_status` 和 `cold_war` 上。被接受的 `break_up` 之后，它的 `composed_relation` 是前任关系之一（见下）。
`event` 是 `travel_together` 接受时开始的旅行、`bathe_together` 接受时开始的淋浴或泡澡、她提议更进一步被接受时开始的 `body_washing_together` 或 `hot_tub_together`、`sleep_together` 接受时开始的 `having_sex_together`、
`fall_asleep_together` 接受时开始的 `asleep_together`，`eat_together`、`formal_dinner` 接受时开始的那顿饭，或 `bail_out` 被拒绝时开始的 `taken_away`（`"offline": true`）；其余任何拒绝、`bail_out` 的接受，以及 `confess`、`partner_up`、`propose`、`break_up` 的所有回答都为 `null`。
她的生成失败、回复为空，或用户有更新的消息先落库时，`message` 为 `null`：回答和它做的一切照样生效。

**被接受的一起洗澡和更进一步带她的图。** 请求带 `image`、部署配了 `[tasks.chat_image_prompt_compose]` 时，她对被接受的 `bathe_together`、`body_wash_together` 或 `hot_tub_together` 的回应
带一张委托出去的图，和事件消息一样（见[事件](#post-v2compsessionsession_idevents)）：composer 把她刚说的话当作最近场景的最后一行来读，
以接受时开始的事件（淋浴或泡澡、泡泡浴或按摩浴缸）为她的状态。响应多出 `image_request`，内容与
[`GET …/image-request`](#get-compchatsession_idmessagesmessage_idimage-request) 相同（base64 的 `composed_prompt`、
`image_ref: "face"`、`aspect_ratio`），按聊天回合的 `image_request` 帧去渲染。没有图时响应里没有这个字段：拒绝、其他种类、不带 `image`、
没有 composer、合成失败（这时她的话不带图，回答照旧成立），或合成 prompt 没有记录下来。这张图的审计行 `source = "event"`
（见 [LLM audit](llm-audit.zh.md#enginechat_images_events)）。

```json
{"status": "accepted",
 "message": {"message_id": "…", "content": "那快过来，水我放好了", "sent_at": "2026-12-22T23:40:00Z", "occasion": "life_choice"},
 "affinity": {"…": "…"},
 "event": {"kind": "bathing_together", "category": "short", "offline": false, "started_at": "2026-12-22T23:40:00Z", "ends_at": "2026-12-23T00:10:00Z", "message_id": null, "text": null, "beats_left": 0},
 "image_request": {"message_id": "…", "composed_prompt": "<base64>", "image_ref": "face", "aspect_ratio": "3:4"}}
```

用户不调用这个路由时，还有两件事会让选择结算：

- **不理会。** 选择待回答期间到达的第一条普通用户文字消息（不带 `action` 的轮次）会转换它：状态变为 `ignored`，不论哪种都没有代价、没有事件，
  这一轮照常运行。不改任何档位。只有在她提出之后发出的消息才会触发。动作轮次不会结算它，`/open` 和 reaction 也不会。
- **过期。** 她提出 24 小时后，这次选择处处读作已过期：delta 上的 `life_choice` 不再附带，这个路由返回 `409`，之后的消息什么都不转换，也没有任何代价。

结算和一条进来的消息按事务竞争；先写入的赢，输的一方得到这个路由的 `409`。

**状态变了。** 动作轮次不会结算她待回答的请求，所以请求等着的时候状态可能已经变了（她的 `propose` 还在等，用户自己的 `break_up` 被接受了）。
`confess`、`partner_up`、`propose` 或 `break_up` 的回答到达时，如果状态已经不是这种请求会从中提出的状态，就返回 `409`，什么都不写；请求自己过期。
只看状态：冷战里提出的 `break_up`，冷战结束之后照样可以回答。

错误。下面这些拒绝用流前错误的响应体 `{code, message, user_message}`：

| 状态码 | code | 何时 |
|---|---|---|
| 400 | `invalid_payload` | `tier`、`prompt_traits` 或 `audit` 格式不对 |
| 400 | `byoc_unsupported` | 这个 session 属于 BYOC 实例 |
| 403 | `session_forbidden` | session 不是调用方的 |
| 404 | `session_not_found` | session 不存在 |
| 404 | `life_choice_not_found` | 这次选择不属于这个 session |
| 409 | `wrong_channel` | 语音或群 session，或约会的子会话 |
| 409 | `life_choice_closed` | 选择已经结算（被这个路由，或被用户的消息），或已过期；状态已经变成这种请求不会从中提出的状态，什么都不写；或者这是一条存量的 `ask_for_space`，已退役的种类从不回答 |

`response` 不是 `accept` 或 `decline`、`image.aspect_ratio` 不受支持（流前错误的响应体，code 为 `unprocessable`，不论哪一种、哪种回答，什么都不写），或其他字段格式不对返回 `422`；达到单用户并发上限返回 `429`，这一步发生在写入任何东西之前，所以选择仍然开着。

流式：先给已提交的回答，再边生成边给她的回话。见
[`/open`、`/events`、`/life-choices` 的流式响应](#openeventslife-choices-的流式响应)。

### `POST /v2/comp/session/{session_id}/activities/{activity_id}/end`

结束一场[约会](activities.zh.md)并结算它。`session_id` 是发出邀约的那个会话，不是约会的子会话；`activity_id` 是客户端拿到的
`activity` 的 `id`。没有请求体。

还在进行的约会现在结束：它的 `on_a_date` 事件在这次请求时结束。已经到点的保留原有的结束时间。两种情况下，约会都在这次调用里结算：
约会判官整场读一次，它的结论挪动这段关系（每条线最多一档），约会进入这段关系的记忆（见 [activities.zh.md → 结算](activities.zh.md#结算)）。
已经结算过的约会（不论是由这个路由、一次发送还是 `/open` 结算的）返回它存下的结果，所以重复调用不改变任何东西，客户端可以在自己的计时器到点时随时调用。

```json
{"activity": {"id": "…", "sub_session_id": "…", "duration": "short", "place": "海边的餐厅", "content": "吃一顿大餐", "status": "settled", "started_at": "2026-11-12T12:00:00Z", "ends_at": "2026-11-12T12:40:00Z",
              "effective_deltas_computed": {"bond": 0.03, "chemistry": 0.02},
              "label_changes": {"bond": {"from": "friend", "to": "close_friend"}}},
 "affinity": {"bond_tier": 3, "chem_tier": 2, "bond_label": "close_friend", "chemistry_label": "flirtation", "…": "…"},
 "effective_deltas": {"warmth": 0.02, "trust": 0.05, "intrigue": 0.01, "intimacy": 0.03, "patience": 0.0, "tension": 0.01},
 "effective_deltas_computed": {"bond": 0.03, "chemistry": 0.02},
 "label_changes": {"bond": {"from": "friend", "to": "close_friend"}}}
```

`activity` 是这场约会，`status: "settled"`，`ends_at` 是它结束的时刻。`affinity` 是约会之后的这段关系，形状同
[`GET /bff/v1/comp/affinity/{session_id}`](#get-bffv1compaffinitysession_id) 里的 `affinity`。`effective_deltas` 是约会挪动的量，
即它的好感度事件提交的值；没有写事件时为 `null`：约会里没有一轮得到回复，或这期间这段关系被归档了。

`effective_deltas_computed` 和 `label_changes` 是同一条事件按线记下的结果，形状同[每回合 delta 路由](#get-bffv1compaffinitysession_idevent)：
每条线挪了多少，标签从哪个变到哪个。这两个键在顶层总会出现：没有写事件时 `effective_deltas_computed` 为 `null`；`label_changes` 这时为 `null`，
没有标签变化时也为 `null`。`activity` 里的这两个键在约会结算并写了事件之后才出现（`label_changes` 只在有标签变化时出现），其余情况下省略，
所以已结算约会的 `activity` 在这里和邀约那一行的[历史回执](#get-compchatsession_idhistorylimit20offset0)里是同一个对象。

约会还没人结算时，这次调用要等判官（最多 45 秒）。结算在自己的任务里运行：客户端断开不会让它停下，再调用一次就能读到结果。

错误带流前错误的响应体 `{code, message, user_message}`：

| 状态码 | 代码 | 何时 |
|---|---|---|
| 403 | `session_forbidden` | 会话不是调用者的 |
| 404 | `session_not_found` | 会话不存在 |
| 404 | `activity_not_found` | 这个活动不是该会话的约会 |
| 409 | `wrong_channel` | 语音或群会话，或约会的子会话：请用父会话的 id |
| 409 | `activity_settling` | 另一个请求正在结算这场约会；稍后再调用 |

### `PUT /v2/comp/session/{session_id}/message/{message_id}/reaction`

给角色的某条消息点一个 emoji。session 可以是 1:1 的，也可以是群；在群里，这条消息是某位成员说的话。请求体 `{"emoji": "👍🏽"}`；必须恰好是一个标准 emoji（含肤色变体与 ZWJ 组合），并且在部署允许的范围内（`GET /v2/comp/reactions`）。每条消息只有一个 reaction：发另一个 emoji 会替换，重复发当前这个不做任何改动。

```json
{"message_id": "…", "emoji": "👍🏽", "reacted_at": "2026-10-05T12:00:00Z"}
```

返回的 `emoji` 是完整限定形式（`❤` 存为 `❤️`）。角色会在下一个文字回复回合看到用户上一条消息之后新点的 reaction；reaction 本身不触发回复，也不影响亲密度。在群里，下一轮用文字回复的每位成员都会读到它，被按的那位读到的是自己的话（见 [group-chat.zh.md](group-chat.zh.md#用户给成员的消息按表情)）。

部署配了 [`[tasks.chat_reaction]`](model-config.zh.md#taskschat_reaction--她给用户消息按表情opt-in) 时，她也会按：在她回复过的 1:1 聊天回合之后，她可能从同一个范围里挑一个 emoji 按在用户那条消息上。她的 reaction 存在用户那一行上，通过[历史](#get-compchatsession_idhistorylimit20offset0)读取；没有流帧通知，不影响亲密度，本路由既不能设置也不能撤掉它（对用户行返回 `409`）。群里入座的成员也可以各自这样按，用户那一行把它们放在 `reactions` 里返回（见 [group-chat.zh.md](group-chat.zh.md#成员按表情)）。

错误：`400`（不是恰好一个标准 emoji，或不在允许范围内）、`403`（不是你的会话）、`404`（会话或消息不存在）、`409`（不是 assistant 消息）。

### `DELETE /v2/comp/session/{session_id}/message/{message_id}/reaction`

撤掉 reaction。返回 `204`，原本没有也一样。错误同上（`403` / `404` / `409`）。

### `GET /v2/comp/reactions`

允许的范围：全部标准 emoji 都允许时返回 `{"allowed": null}`，否则返回 `{"allowed": ["👍", "❤️", …]}`——按部署配置顺序列出的基础形 emoji，列出的 emoji 的所有肤色都允许。

### `GET /comp/chat/{session_id}/history?limit=20&offset=0`

分页读消息历史：取最新的 `limit` 行（`offset` 往更早翻页），按从旧到新返回。`limit` 默认 20（上限 50）。

```json
{
  "session_id": "…",
  "messages": [
    { "id": "…", "role": "assistant", "content": "",  "sent_at": "…", "image": true },
    { "id": "…", "role": "assistant", "content": "…", "sent_at": "…", "channel": "product_qa" },
    { "id": "…", "role": "user",      "content": "嗨…",     "sent_at": "…", "read_at": "…" },
    { "id": "…", "role": "assistant", "content": "Bishop。", "sent_at": "…", "read_at": "…" }
  ],
  "total": 4
}
```

`id` 是稳定的消息 id（`engine.chat_messages` 行主键），下面的 `image-request`
路由收的就是它。`role` ∈ `user | assistant | system_error`。每条记录还带一个可选的
`channel` 字段——`"product_qa"` 标记 v3.4 之前的出戏产品问答（排除在伴侣上下文/记忆之
外，与其重放时的 `action_type` 一致）；普通轮次省略该字段。`read_at` 是已读
回执，**未读时整个键都不出现** —— 见下面这条路由。

`image: true` 只出现在把画图委托给消费方的 assistant 行上；其余行整个键省略
（不会是 `false`）。它是 `image-request` 路由的发现半边：把带标记那条的 `id`
喂给该路由即可，不必逐条试探。带标记的行在那条路由拿到 `404`，意味着
composed prompt 当时就没记下来——真的取不回来了，应当如实呈现，而不是把图
静默丢掉。这个标记同时让重连的客户端知道某一轮承诺过一张图（`image_request`
SSE 帧是整轮最后一帧且只走线上——在它发出前断线，光看 history 本来无从察觉）。

`image_withheld: true` 只出现在判了发图而请求没有 `image` 块的 assistant 行上
（见[没有交付的图](#a-withheld-picture)），其余行整个键省略。这样的行没有提示词，
`image-request` 路由返回 `404`。

`sources`（只出现在 assistant 行上，其余省略）列出这条回复[联网搜索](#web-search)查到的网页，每项 `{title, url}`。

`reply_to_message_id` 回显 `user` 行发送时带的引用（见上面**可选：引用**）：
它引用的那条消息的 id，一定在同一个 session 里。

`action`（只出现在用户行上）是这一行发送时带的动作，该回合生效之后附 `response`（`"accept"` | `"refuse"`）。`sex_together` 的名称以 `name_base64`、自定义穿着以 `custom_base64` 返回，不管请求怎么发，从不返回纯文本。

`turn`（只出现在用户行上）说明这一行所在的回合进行到哪一步：

```json
{ "id": "…", "role": "user", "content": "还有一件事", "sent_at": "…",
  "turn": { "status": "pending", "merged_into": "…" } }
```

| `status` | 含义 |
|---|---|
| `pending` | 在等待，或正在生成 |
| `answered` | 回合已结束，她回应了 |
| `ghosted` | 回合已结束，她有意不回 |
| `failed` | 回合已结束，留有一条 `system_error` 通知 |

`merged_into` 只在这条消息[与后面的一条合并回答](#post-v2compsessionsession_idmessageasync)时出现：它是后面那条消息的 id，也就是回复或通知的 `user_message_id` 所指的那条，`status` 则是那一轮的状态。显示“正在输入”的客户端，在没有任何用户行处于 `pending` 时收起它；她有意不回的那一轮不会留下别的迹象。流式、异步和群聊的回合都带 `turn`；从没有过队列行的用户行省略它，例如语音里的一句话、改图的指令。

`activity`（只出现在被接受的 `date` 邀约那一行用户消息上，其余行都省略，被拒的邀约也省略）是这次邀约开启的约会，形状与流里的
`final.activity` 相同，`status`（`ongoing`、`ended` 或 `settled`）按响应时刻算。它的 `sub_session_id` 也是这个路由能读的会话：约会自己的行用这个 id 读。
约会结算并写了事件之后，回执还带 `effective_deltas_computed` 和 `label_changes`（后者只在有标签变化时出现），与
[结束路由](#post-v2compsessionsession_idactivitiesactivity_idend)返回的 `activity` 是同一个对象。

`reaction`（没有 reaction 的行上省略）为 `{emoji, reacted_at}`，是对方对这一行的 reaction：assistant 行上是用户按的，1:1 和群都一样；1:1 的用户行上是她按的，由 [`chat_reaction`](model-config.zh.md#taskschat_reaction--她给用户消息按表情opt-in) 任务在回合之后写入。她的 reaction 落在该回合的 `final` 帧之后，所以回合刚结束时读到的那一页可能还没有它。

`reactions`（只出现在群 session 的用户行上，没有 reaction 的行上省略）是群成员给这条消息按的 reaction，按时间从早到晚：`{member_session_id, emoji, reacted_at}` 的数组。`member_session_id` 是那位成员的 1:1 session，也就是群里的一句话作为 `speaker_session_id` 带的那个 id；那条 session 没了之后它省略，reaction 仍在。群的用户行从不带 `reaction`，1:1 的行从不带 `reactions`。它们同样落在该回合的 `final` 帧之后（见 [group-chat.zh.md](group-chat.zh.md#成员按表情)）。

`speaker_session_id`（只出现在群 session 的 assistant 行上，其余省略）是说这句话的成员 session；已离群的发言者，其名字通过 session 再到 instance 解析。

`joined`（只出现在群 session 里[进群轮次](group-chat.zh.md#进群轮次)的用户行上，其余行都省略）是用户那次发送加进来的成员 session id 的数组。这一行的 `content` 可能为空白。

`occasion`（只出现在角色主动写下的 assistant 行上，其余省略）说明她为什么开口：这一行的 `metadata.proactive`，取值为 `birthday`、`holiday`、`first_meet`、`returning`、`just_opened`、`check_in`、`event_beat`（事件[剧本](life-events-needs.zh.md#事件的剧本)的下一拍）、`event`、`life_choice`（她提出任何一种生活选择的请求，以及她对回答的回应）或 `cold_war`（她说[冷战](life-events-needs.zh.md#冷战)刚刚开始；不带选择）。适配了[生活选择](#post-v2compsessionsession_idlife-choiceschoice_id)的客户端读到 `life_choice` 时，应当重新拉一次好感度 delta。

`life_choice`（只出现在她提出请求的那条 assistant 行上，其余行省略）是这一行向用户提出的选择，以及它现在的状态，这样重新加载的客户端或第二台设备也能在她的请求与她的回应之间画出用户的回答：

```json
{ "id": "…", "role": "assistant", "content": "…", "sent_at": "…", "occasion": "life_choice",
  "life_choice": { "id": "…", "kind": "propose", "status": "accepted", "resolved_at": "2026-10-30T12:00:00Z" } }
```

`kind` 为 `confess`、`partner_up`、`propose`、`break_up`、`sleep_together`、`fall_asleep_together`、`travel_together`、`bathe_together`、`body_wash_together`、`hot_tub_together`、`formal_dinner`、`eat_together` 或 `bail_out`，较早的行上还可能是已退役的 `ask_for_space`。`status` 为 `pending`、`accepted`、`declined`、`ignored` 或 `expired`；`expired` 是超过 24 小时的 `pending` 选择，在这一页返回时现算，不落库。`resolved_at` 在状态为 `pending` 或 `expired` 时是 `null`；`accepted` 和 `declined` 时是回答落库的时刻，`ignored` 时是用文字回答她的那条用户消息的 `sent_at`。后面她的回应行照常带 `occasion: "life_choice"`。好感度 delta 里的 `life_choice` 字段是另一个对象，仍然只在待回答时出现。

`user_message_id` 指向产生这一行的那一轮的 `role='user'` 行。assistant 行和
`system_error` 通知行上都有，user 行本身省略。通知行最要紧：队列 worker 和
陈旧认领回收器是在客户端早已断线之后才写它们的，history 是客户端唯一能读到的
地方 —— 而一条不知道对应哪一轮的通知没有用。不要假设最新那条 user 行就是它。键出现即为真的
约定同上——普通轮次省略；锚点没解析成功的轮次也省略，因为没有可指的气泡。
那次失败以 `metadata.reply_to_error` 记在行上，只供审计；客户端要知道自己的
引用被丢掉了，应当看它发出那一轮的 SSE，而不是翻 history。

### `GET /comp/chat/{session_id}/messages/{message_id}/image-request`

取回一条已落库图片轮的 `image_request` 载荷——给没收到 SSE 帧的消费方
（异步轮次；帧发出前就断线的 stream 客户端）的补取通道。鉴权与会话归属检查与
`history` 相同。

```json
{ "message_id": "01J…", "composed_prompt": "5YaZ5a6e…", "image_ref": "face", "aspect_ratio": "3:4",
  "companion": {"member_session_id": "…", "instance_id": "…"} }
```

字段与 SSE 帧一致：`composed_prompt` 是 UTF-8 wire prompt 的 base64（`STANDARD`）；`companion` 只在
群聊双人图上出现；`image_ref` 在该键加入前落库的旧行上缺省。**缺省是「未知」，不是 `face`**——
把缺省默认成 `face`，会让 `previous` 参照的轮次拿错参考图重画。消息不是图片轮、或该轮的 compose
事件当时没写成（审计写入是 fail-open）时返回 `404`——后者意味着 prompt 已无从取回，
消费方应把该轮当纯文本处理。

### `POST /comp/chat/{session_id}/read`

把这个 session 里所有不是用户自己写的消息标记为已读。鉴权、归属校验、归档
session 返回 404 的行为，与上面的 history 路由完全一致。

```json
{
  "session_id": "8a1f0c2e-4b6d-4f8a-9c31-2d5e7f0a1b3c",
  "marked": 7
}
```

只写不判：engine 落一个时间戳就到此为止。它不推送，也不定义已读该长什么样。群 DTO
带 [`unread_count`](group-chat.zh.md#管理)，即这次调用会盖章、且客户端会显示的行数；1:1 会话则由客户端从
history 记录里读 `read_at`，自己决定怎么渲染。

`marked` 只算**这一次调用**打上的行数，所以重复调用返回 `200` 加 `0`，已有的时
间戳不会被往后推。每次挂载都调一次也不会造出假事件。

有一个 role 在这里够不到，正是用户自己写的那个。`user` 行带的是 engine 自己
的打点，在她拿到这条消息时写入；它不说明她回不回。1:1
文字行在这一轮越过离线 ghost 之后打点，有没有判官 prompt 都一样。之后因
[goodwill](affinity-model.zh.md#goodwill) 或因[按分数掷骰](ghost-mechanics.zh.md#掷骰)而没有得到回复的，也打点：她看到了，选择不回。

语音 session 一样接受，它的 `assistant` 行照标不误 —— 只有 engine 自己那个写者
是纯文字路径专用的，所以永远不打点的是语音的 **`user`** 行。

**`read_at` 不出现要读作「没有回执」，不是「还没读」。** 这些 `user` 行永久不打点：
语音和群 session 的、改图指令的、[她离线期间](ghost-mechanics.zh.md#engine-强制的-ghost)被 ghost 的。

详见 [2026-08-19-chat-message-read-at-design.md](superpowers/specs/2026-08-19-chat-message-read-at-design.md)。

## 群聊

群是一条 `channel = 'group'` 的 chat session，没有角色实例，至多 64 位成员，
每位成员是调用者已有的一条 1:1 文本 session。下列路由都要求 JWT 用户拥有该群，
别人的群 id 一律 `404 group_not_found`。轮次、导演与帧的细节见 [group-chat.zh.md](group-chat.zh.md)。

| 方法 | 路径 | 请求体 / 效果 |
|---|---|---|
| `POST` | `/v2/comp/group` | `{title?, member_session_ids: [1..=7]}` → 群 DTO |
| `GET` | `/v2/comp/groups` | `{groups: [...]}`：调用者未归档的群，按 `last_active_at` 倒序 |
| `GET` | `/v2/comp/group/{group_id}` | 群 DTO |
| `PATCH` | `/v2/comp/group/{group_id}` | `{title}`；`null` 清空。`200` 返回群 DTO |
| `POST` | `/v2/comp/group/{group_id}/members` | `{member_session_id}` → `200` 群 DTO |
| `PATCH` | `/v2/comp/group/{group_id}/members/{member_session_id}` | `{admin}`，布尔值：把成员设为或取消[管理员](group-chat.zh.md#管理员)。`200` 返回群 DTO |
| `DELETE` | `/v2/comp/group/{group_id}/members/{member_session_id}` | 踢出成员；`204` |
| `DELETE` | `/v2/comp/group/{group_id}` | 解散（`archived = true`）；`204` |
| `POST` | `/v2/comp/group/{group_id}/message/stream` | SSE 轮次，见 [group-chat.zh.md](group-chat.zh.md#发送) |

群 DTO：`group_id`、`title`（可空）、`members[]`（`member_session_id`、
`instance_id`、`joined_at`、`admin`）、`created_at`、`last_active_at`、`last_message`
（群里还没有可见消息时为 `null`：`message_id`、`role`、`speaker_session_id`、截到 120 字的 `preview`、`is_image`、`sent_at`），
以及 `unread_count`（可见且没有 `read_at` 的 assistant 行，即 [`POST /comp/chat/{session_id}/read`](#post-compchatsession_idread)
会盖章、且 `last_message` 算作可见的那些；没有时为 `0`）。

标题会先去掉首尾空白，长度须为 1 到 64 个字符且不含控制字符，否则 `422 invalid_title`。

下表的每一种拒绝都用流前错误的响应体 `{code, message, user_message}`（两个 `duplicate_*`
代码另带 `original_user_message_id`）。

| 状态 | 代码 | 何时 |
|---|---|---|
| 400 | `invalid_payload` | 发送：`client_msg_id`、`tier`、`prompt_traits` 或 `audit` 格式不对；带了 `byok` 块；`image.force = true` |
| 400 | `byoc_unsupported` | 创建 / 加人：成员 session 属于 BYOC 实例 |
| 404 | `group_not_found` | 群不存在、已解散或不属于调用者 |
| 404 | `session_not_found` | 创建 / 加人：成员 session 不存在或不属于调用者 |
| 404 | `member_not_found` | 踢人 / 设置 `admin`：该 session 不是群成员 |
| 409 | `group_full` | 群里已有 64 位成员 |
| 409 | `wrong_channel` | 成员 session 不是文本 session；发送时，该 session 不是群 |
| 409 | `session_archived` | 成员 session 已归档 |
| 409 | `instance_already_member` | 另一位成员是同一个角色实例 |
| 409 | `group_empty` | 向没有成员的群发送 |
| 409 | `duplicate_in_progress` | 发送：同一个 `client_msg_id` 的轮次还在进行 |
| 409 | `duplicate_failed` | 发送：该 `client_msg_id` 的轮次已终止性失败，需换一个新的 |
| 409 | `members_changed` | 发送：`expected_members` 与群当前的活跃成员集合不一致 |
| 422 | `invalid_title` | 标题为空白、过长或含控制字符 |
| 422 | `unprocessable` | 创建时成员列表为空；发送时 `content` 为空白且没有 `joined`、`content` 过长、`image.aspect_ratio` 不支持、`image.style_text` 过长，或点名的、`joined` 里的不是群成员 |
| 429 | `rate_limited` | 发送：达到每用户并发流上限 |

发送的请求体里，`joined`（`[member_session_id]`）列出用户刚加进来的成员，并允许 `content` 为空白；群里随后对他们作出反应
（见[进群轮次](group-chat.zh.md#进群轮次)）。

发送的请求体接受 1:1 的 `audit` 块，它随每位发言者的回复调用发出。失败的发言者有两种帧序列：
聊天链用尽时，每次尝试发一对 `meta → done{truncated:true}`，最后发 `speaker_error`；回复请求
构建失败或图片行落库失败时，只发一个 `speaker_error`。触发生成超时的轮次不运行 post-process。
轮次还在进行时重发它的 `client_msg_id` 得到 `409 duplicate_in_progress`；结算之后重发则重放已落库的行
（见 [group-chat.zh.md](group-chat.zh.md#发送)）。

以下路由原样接受群 session id：`GET /comp/chat/{session_id}/history`、
`GET /bff/v1/comp/chat/{session_id}/history`（含游标）、
`POST /comp/chat/{session_id}/read`、
`GET /comp/chat/{session_id}/messages/{message_id}/image-request`。

## 语音

### `POST /comp/voice/{session_id}/turn/stream`

精简的语音频道轮次：进来一条转写好的用户话，出去一条流式文本回复。STT 和 TTS
完全是调用方的事，引擎从不碰音频（见
[voice-call parts 设计文档](superpowers/specs/2026-07-07-voice-call-parts-design.md)）。

返回 `text/event-stream`，帧集合更小：`delta`* 之后接一个终结的 `done`，或者
单独一个 `error`——帧的形状与上面的聊天消息流一致，但**没有** `meta` 帧，也没有
`action_type`。带余效或需求的通话，每一轮都会在第一个 `delta` 之前发一个与聊天消息流形状相同的
`body_state` 帧。

session 必须是**语音频道** session（否则 `409 wrong_channel`）——通过
`POST /comp/chat/start` 带 `"channel": "voice"` 拿到。语音是每个部署自行选择
开启的：model config 里没有 `[tasks.chat_voice]` 块时，该端点返回
`501 voice_disabled`。实例是 BYOC 实例的 session 返回 `400 byoc_unsupported`。

prompt 精简但不失忆：人格 + 语音指令 + 首轮生成、此后每轮都发（其中观念每轮重新过滤）的
**引导快照（bootstrap snapshot）** + 一行由该 session 好感度推导出的关系描述
（bond/chemistry 档位）+ 本轮的**召回块**。历史窗口是以本轮用户消息收尾的
8 条消息（4 个来回）——比聊天路径的窗口短，因为更长程的记忆改由引导快照和召回承担。语音
**单轮**不写入任何记忆，也不启动任何抽取，但它的行之后会被读到。它计入所在关系的
扫描：扫描把通话和同一段关系的文字行一起读，从中写出记忆、片段和纪事，
之后的语音通话和文字聊天都能召回；部署方可以用
`DREAMING_VOICE_DISABLED=1` 关掉——见
[memory-layers.zh.md](memory-layers.zh.md#语音轮次)。[观念抽取](insights.zh.md#何时运行)
会把用户在通话里说的话和他其他未读的行一起读，时机是之后的某个文字轮或群聊轮，或者他闲置之后。

**引导快照**（仅首轮组装，随后冻结进 `chat_sessions.metadata.voice_bootstrap`，
此后每轮都从中读取——provider 是无状态的，线路上不存在"只注入一次"这回事）。它有七部分：

| 部分 | 所在的块 |
|---|---|
| 用户的[观念](insights.zh.md#语音)，取首轮 `memory_scope` 放行的那些 | `[关于他]` |
| 用户告诉过这个角色的处境 | `[他告诉过你的事]` |
| 这段关系的开头和弧线，有弧线之后才有 | `[你们的故事]` |
| 上一通语音通话最后 8 条消息的文字记录 | `[上次通话]` |
| 通话所读亲密度那条记录所属的文字 session 的余效 | `[身体状态]` |
| 通话开始时角色的需求（她的情绪只在 `body_state` 帧里，不进 prompt） | `[身体状态]` |
| 用户说过的[界限](memory-layers.zh.md#limits) | `[limits]` |

整通电话保持她的余效和需求不变，不推进。各部分独立、静默降级——组装失败时标记位不落，下一轮重试。
其中观念每轮都要再过滤一次，按当轮的 `memory_scope`，以及当轮档位下的[亲密度门控](memory-layers.zh.md#亲密度门控)。
部署[按来源与概率注入观念](insights.zh.md#语音)时，只在冻结快照的那一轮掷一次，快照里只有掷中的行。
其余按冻结时的样子发送，`[limits]` 不看任何一轮的 scope。通话结束后，这份副本仍然留着
（见 [memory-layers.zh.md](memory-layers.zh.md#语音轮次)）。

**每轮召回**（每轮都跑，只读）：对聊天路径同样的 `companion_memories` 分层
做一次更小的向量检索，受 `memory_scope` 和[亲密度门控](memory-layers.zh.md#亲密度门控)约束，300 ms 预算内完成——超时或
检索失败只是丢掉这一轮的召回块，绝不报错。部署设置了 `recall_chance` 时，这一轮召回的每条共享行还要[掷一次](memory-layers.zh.md#召回)，可能不显示。去掉空白和标点后不足 4 个字母
数字字符的话语（嗯 / 好啊 / 哈哈这类应和词）直接跳过召回，不发起 embedding
调用。部署方可以用 `[tasks.chat_voice] recall = false`（默认 `true`）强制
关闭召回，不管请求里传了什么 `memory_scope`——详见
[model-config.zh.md](model-config.zh.md)。

Body 字段：

- `content` —— 用户说的那句话。最长 4096 字符。
- `client_msg_id` —— 26..36 个 ASCII 可打印字符（任意 UUID 或 ULID）。同一组
  `(session_id, client_msg_id)` 重放，**只有在该轮次已经产生了结果时**才算
  冲突：已经存在一条 assistant 回复（重试会重复计费），或者该轮次被主动
  打断过（见下面的
  [`turn/interrupt`](#post-compvoicesession_idturninterrupt)）——这两种情况
  都返回 `409 duplicate`。两者都不成立时——异常断连，或者候选模型全部失败、
  上游调用耗尽——重放会**重新生成**：复用已落库的 user 行，发起一次新的调用，
  而不是报错。走这条修复路径时，请求体里的 `content` 会被**忽略**；已落库
  的那句话才是权威版本（内容不一致只会记一条 warn 日志，绝不会拒绝请求），
  因为每轮召回会把这段文字当作查询向量，同一轮次的多次尝试之间不能漂移。
  这也意味着：客户端在收到 `Error { retryable: true }` 帧之后再重试，现在
  真的能成功了，不会再被本该放行的重复检查挡回去。
- `affinity_scope`（可选）—— 字段名、取值空间、默认值（`"bond"`）都与
  [聊天消息流](#post-compchatsession_idmessagestream) 相同：命名值
  `"full" | "bond_and_chemistry" | "bond" | "chemistry" | "none"`，或轴名
  数组（如 `["warmth", "trust"]`）。语音按「半句」粒度注入，解析出的轴会
  压平成关系描述的两半：bond 半（warmth / intimacy / tension 任一激活）与
  chemistry 半（trust / intrigue / patience 任一激活）。审计：**user** 行在
  `metadata.affinity_scope_raw`（及 `metadata.memory_scope_raw`）记录原样
  取值，均为请求带了该字段才写；**assistant** 行保留解析后的
  **`metadata.affinity_scope`**——同一个 6-bool 对象（`warmth` / `trust` /
  `intrigue` / `intimacy` / `patience` / `tension`），与
  [聊天消息流](#post-compchatsession_idmessagestream) 写入的形状逐字节
  一致——并新增解析后的 `metadata.memory_scope`。
- `memory_scope`（可选）—— 字段名、枚举值、默认值
  （`"neutral_and_relationship"`）都与
  [聊天消息流](#post-compchatsession_idmessagestream) 相同。session 里
  **首个成功组装快照的轮次**中，它决定快照里放什么：哪些类别的观念，有没有处境行和
  弧线。界限不管 scope 是什么都在快照里。每一轮它还会门控冻结的观念和当轮的召回块。
  之后的轮次可以把观念收窄，但补不回首轮没放进去的。

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -d '{"content":"你今天在干嘛？","client_msg_id":"01JABCDEFGHJKMNPQRSTVWXYZ0","affinity_scope":"bond","memory_scope":"neutral_and_relationship"}' \
  http://localhost:8080/comp/voice/{session_id}/turn/stream
```

### `POST /comp/voice/{session_id}/turn/interrupt`

上报一次主动打断（barge-in）：companion 的回复还在播放的时候，用户开始说话了。

**这个端点不负责停止生成。** 客户端断开 `turn/stream` 的 SSE 连接就已经做到
这件事——stream 生成器在当前的 await 点被 drop，连带把上游连接也关掉了。这个
端点唯一的任务是记录**用户实际听到了什么**，这正是被 drop 掉的生成器再也做不
到的事：它的落库步骤在流式循环之后才跑，drop 时根本不会执行到。这里是纯 JSON
的请求/响应——不是 SSE 路由。

**没有 `501 voice_disabled` 门槛**，跟 `turn/stream` 不一样。这个端点不发起
任何 LLM 调用，只是写几行数据库记录；把它也挂在 `[tasks.chat_voice]` 上，会
导致部署方运行中途改配置时，一通正在进行的电话的打断请求跟着失败。

Body：

```json
{ "client_msg_id": "01JABCDEFGHJKMNPQRSTVWXYZ0", "spoken_text": "你今天过得" }
```

- `client_msg_id` —— 被打断的那个轮次，格式跟 `turn/stream` 一样：26..36 个
  ASCII 可打印字符。**必须是该 session 最新的一个 user 轮次**——见下面的守卫。
- `spoken_text` —— TTS 实际播放出来的内容，原样传。可以是空字符串（用户在
  任何声音播出之前就打断了）；空字符串不会写入任何 assistant 内容——只有
  user 行上的标记会记录下发生过一次打断。最长 4096 字符。

Response `200`：

```json
{ "message_id": "01JABCDEFGHJKMNPQRSTVWXYZ0" }
```

`message_id` 是现在持有这段话的 assistant 行 id；如果什么都没播出、也没有
回复行可指，就是 `null`。

**最新轮次守卫。** 如果 `client_msg_id` 指向的不是该 session 最新的 user 行，
会被 `409 not_latest_turn` 拒绝。没有这层守卫，下面的 upsert 就能让客户端改写
**任意一条历史** assistant 回复的 `content`——你只能打断正在说的那句话。这给
客户端加了一条顺序要求：**打断请求要在下一轮开始之前发出。** 迟到的打断会被
拒绝，该轮次就退化成异常断连状态（可以走上面 `turn/stream` 的重新生成路径
恢复），而不会去改写历史。

**Upsert 语义（完成竞态）。** 断连和打断 POST 是两次独立的往返请求，服务器
可能还没处理完 SSE 的断开信号，`turn/stream` 自己在流式结束后的落库就有可能
同时落地。两个写入者落的是同一条 assistant 行（以 user 行的 id 为键，
`ON CONFLICT (user_message_id) WHERE role='assistant' AND channel='voice'`），
所以不管到达顺序如何，最终都只会剩一行，而它的 `content` 永远以打断上报的为
准：

| assistant 行 | `spoken_text` | 结果 |
|---|---|---|
| 不存在 | 非空 | 插入一行，`truncated = true` |
| 不存在 | 空 | 不写 assistant 行 |
| 已存在（竞态） | 非空 | 覆盖 `content`，`truncated = true`；保留 `generation_id`（join 进 `llm_generations` 的 key）和 `affinity_scope` / `memory_scope` 元数据 |
| 已存在（竞态） | 空 | `content` 保持不动 |

同一轮次重复调用打断接口是幂等的——标记和 upsert 都以 user 行的 id 为键，重试
不会让行数翻倍。

**这张表之外还有一种竞态：同一轮次的两个 `turn/stream` 生成器。** 比如一个
因断连而孤儿化、但还存活的生成器（TCP 重传会让它再活几十秒），撞上了客户端
重试发起的另一个生成器——这里没有打断参与，上面四行都不适用，因为没有标记
能让某一方权威。这种情况是 `content`、`truncated` 和审计列**一起**由后落地
的那一次调用说了算（last-writer-wins），绝不会出现某一次生成的正文配上另一
次生成的 `generation_id`；实现见
`crates/eros-engine-store/src/chat.rs` 里 `insert_voice_assistant_message`
的 `ON CONFLICT` 子句。

状态码梯度：

| 状态码 | code | 何时 |
|---|---|---|
| 200 | — | 打断已记录（见上面的 body） |
| 400 | `invalid_payload` | `client_msg_id` 不在 26..36 个 ASCII 可打印字符范围内 |
| 401 | — | JWT 缺失 / 格式错 / 过期 / 密钥不符（响应体为空） |
| 403 | `session_forbidden` | session 不属于该 JWT 用户 |
| 404 | `session_not_found` | `session_id` 不存在 |
| 404 | `turn_not_found` | `client_msg_id` 在该 session 里找不到对应的 user 行 |
| 409 | `wrong_channel` | session 不是语音频道 session |
| 409 | `not_latest_turn` | 指定的轮次不是该 session 最新的 user 行 |
| 422 | `unprocessable` | `spoken_text` 超过 4096 字符 |

```bash
curl -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -d '{"client_msg_id":"01JABCDEFGHJKMNPQRSTVWXYZ0","spoken_text":"你今天过得"}' \
  http://localhost:8080/comp/voice/{session_id}/turn/interrupt
```

### `POST /comp/chat/{session_id}/messages/speech`

把她发过的最多八条聊天消息，转成同样的文字加上行内语气标签（`[whispers]`、`[sighs]`……），交给调用方的
TTS 模型。部署没有 [`[tasks.chat_speech]`](model-config.zh.md#taskschat_speech--聊天消息的语气标注opt-in) 时关闭。
engine 自己不发声，也不存结果：合成一次，把音频留下。

每条消息按 engine 对它知道的事来判断：角色写好的人设、这条消息写成的语气（`metadata.tone`；`emotional`、`erotic`、`focused`、`mean`、`drowsy` 各有自己的一句提示）、两人此刻的关系
（语音频道那句关系描述，取这个会话的亲密度、这条消息记下的 scope；约会读母会话的）、以及它前面的四行。
每条消息调一次模型，同时进行。

请求体：

```json
{ "message_ids": ["…", "…"], "rewrite": false, "stream": false }
```

| 字段 | 取值 |
|---|---|
| `message_ids` | 这个会话里 1 到 8 条不重复的消息 id，和历史接口返回的一样 |
| `rewrite` | 可选，默认 `false`：她的话一字不改，只加标签；emoji 和括号里的旁白删掉或改成标签。`true` 时允许模型把这句改得更适合念出来 |
| `stream` | 可选，默认 `false`。`true` 或请求头 `Accept: text/event-stream` 时以流返回 |

**JSON 响应** —— 请求体格式正确就回 `200`，每个 id 一项，顺序和请求一致：

```json
{ "items": [
  { "message_id": "…", "text": "[whispers] 你怎么才来 [sighs] 我等好久了",
    "truncated": false, "model": "…", "usage": { … }, "generation_id": "…" },
  { "message_id": "…", "error": { "code": "not_speakable", "message": "…" } }
] }
```

| 单项错误 | 何时 |
|---|---|
| `not_found` | 这个会话里没有这条消息 |
| `not_speakable` | 这条不是她的，或者没有文字 |
| `generation_failed` | 每一个模型都失败了，或者输出是空的 |

`truncated: true` 表示模型提前停了（长度上限或内容过滤，或者有了文字之后连接断了）：文字不完整，念不念由调用方决定。

**流** —— 帧和聊天流相同（`data: <json>`，15 秒一个 `ping`）。各项同时进行，帧会交错；每一帧用 `message_id`
（原消息的 id）标明属于哪一项：

- `delta` —— 某一项正在生成的文字；
- `done` —— 某一项结束：`message_id`、`text`（整句，已去掉首尾空白）、`truncated`、`usage`、`generation_id`；
- `item_error` —— `{ "type": "item_error", "message_id", "code", "message" }`，错误码同上；流继续；
- `final` —— `{ "type": "final" }`，所有项都结束之后。

没有 `meta` 帧。一项不会先发 `delta` 再报 `item_error`。把 delta 边收边送进 TTS 的调用方，要等标签的右括号到了
再送。整个请求失败时发终止的 `error` 帧。

| 状态 | 错误码 | 何时 |
|---|---|---|
| 200 | — | 请求体格式正确（单项各带自己的错误） |
| 400 | `byoc_unsupported` | 会话的角色是自带角色 |
| 401 | — | JWT 缺失或无效 |
| 403 | `session_forbidden` | 会话不属于 JWT 用户 |
| 404 | `session_not_found` | `session_id` 不存在 |
| 409 | `wrong_channel` | 群聊或语音会话 |
| 422 | `unprocessable` | 列表为空、超过八个、id 重复、id 无法解析 |
| 429 | `rate_limited` | 用户的并发流上限（3）已满 |
| 501 | `speech_disabled` | 没有 `[tasks.chat_speech]` |

每次模型调用记进 `engine.llm_generations`（task 为 `chat_speech`）；其余什么都不写。

```bash
curl -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -d '{"message_ids":["<message-id>"]}' \
  http://localhost:8080/comp/chat/{session_id}/messages/speech
```

## 自带角色（BYOC）

BYOC 实例是一个角色引擎从不存储的角色实例。两个路由负责创建；之后 stream、compose 和图片编辑路由在 `character` 字段里接受封装好的角色卡（见上面 stream 端点的「自带角色」段落）。两个路由都需要 bearer token 和 `X-Byoc-Caller-Secret`，后者必须与部署的 `BYOC_CALLER_SECRET` 相符。它们的拒绝响应使用流前错误的响应体 `{code, message, user_message}`。流程、封装格式和记录的内容见 [byoc.zh.md](byoc.zh.md)；卡片格式见 [eros-character-v2.0.md](eros-character/eros-character-v2.0.md)。

### `POST /v2/comp/byoc/init`

空请求体。为新实例生成 key，不写入任何内容。

```bash
curl -X POST -H "Authorization: Bearer $JWT" \
  -H "X-Byoc-Caller-Secret: $BYOC_CALLER_SECRET" \
  http://localhost:8080/v2/comp/byoc/init
```

```json
{ "key": "<base64url, 32 bytes>", "ticket": "<base64url, 32 bytes>" }
```

`key` 能打开为该实例发送的每一张卡片，引擎不会再次展示它，所以请在调用 create 之前存好。`ticket` 向 create 证明引擎确实把 `key` 签发给了这个用户。

| 状态 | 含义 |
|---|---|
| 200 | `{key, ticket}` |
| 401 | bearer 缺失或无效 |
| 403 | `byoc_forbidden`：BYOC 关闭，或 caller secret 缺失或不对 |

### `POST /v2/comp/byoc/create`

请求体 `{"key": "…", "ticket": "…"}`，都来自 init（base64url，padding 可有可无）。创建实例并返回它的 id。

```json
{ "instance_id": "8a1f0c2e-4b6d-4f8a-9c31-2d5e7f0a1b3c" }
```

create 对每个 key 幂等：用同一组 `key` 和 `ticket` 重复调用返回同一个 `instance_id`，重新 create 一个已归档的实例会把它重新激活。之后用 `POST /comp/chat/start` 加 `instance_id` 开会话。

| 状态 | 含义 |
|---|---|
| 200 | `{instance_id}` |
| 400 | `invalid_payload`：`key` 或 `ticket` 不是 32 字节的 base64url |
| 401 | bearer 缺失或无效 |
| 403 | `byoc_forbidden`：BYOC 关闭，caller secret 缺失或不对，或引擎没有把这个 `key` 签发给这个用户 |
| 422 | 请求体不是 `{key, ticket}` |

### BYOC 错误码

| 状态 | 代码 | 何时 |
|---|---|---|
| 403 | `byoc_forbidden` | 上面两个路由，或任何带有 `character` 的卡片路由请求：BYOC 关闭，或 caller secret 缺失或不对 |
| 403 | `byoc_card_rejected` | `character` 无法在实例的 key 下打开 |
| 400 | `invalid_payload` | 卡片路由：BYOC 实例缺 `character`、其他实例带了 `character`、格式错误、超出大小限制，或不是合法卡片，message 里说明哪条规则未通过；async 路由：任何 `character` |
| 400 | `byoc_unsupported` | 该路由无法服务 BYOC 实例：async 发送、`/open`、语音轮次、生活事件、群聊 |

BYOC 实例上的 stream 轮次如果被一次部署打断，会落为 `failed`，`chat_turn_queue.last_error = 'byoc_unavailable'`，并照常写入 `system_error` 行；卡片随进程一起消失了，部署也没有可以兜底的角色。

## Persona

### `POST /persona/{instance_id}/image/compose`

面向单个角色实例的独立图片提示词合成——给「想为任意文本拿一段提示词、而不是走
一轮聊天」的消费方用。**不碰任何聊天状态——不落 session，不落 message，不跑
好感度，不写记忆。** 但每次调用都会被审计——流式模式在客户端断连时有一个
例外（见下文）。实例必须属于 JWT 用户（否则 `403`；不存在时 `404`）。要求配置
`[tasks.chat_image_prompt_compose]`（没有则 `501 compose_disabled`）。

这个端点同时是合成器的调试面：响应携带 `model` 和 `generation_id`，流式模式
把合成器的原始输出逐字透传——调 `filter_prompt` 时最常见的失败是模型没吐出合法
JSON，运维需要看到它实际返回了什么。

Body 字段：

| 字段 | 类型 | 必填 | 备注 |
|---|---|---|---|
| `content` | `String` | 是 | trim 后非空，最长 4096 字符。落入合成器的 `[对方最新消息]` 槽位。 |
| `scene` | `String` | 否 | 落入 `[最近场景]`；省略或空白 ⇒ `（无）`。最长 8192 字符（超出 `422`）。它是合成器的*输入*，不是提示词——引擎绝不会把它复制进 `composed_prompt`，只组装合成器自己的输出。 |
| `style` | `String` | 否 | 与聊天路径相同的三种预设；默认 `realistic`。这个端点不接受 `style_text`。 |
| `aspect_ratio` | `String` | 否 | 与聊天路径相同的允许集；其他值 `422`。 |
| `prompt_variant` | `String` | 否 | 与聊天路径相同的变体选择规则，包括「未命中的 key 回退到内置提示词」。 |
| `stream` | `bool` | 否 | 默认 `true`。 |
| `character` | `String` | 仅 BYOC | 封装好的角色卡。实例是 BYOC 实例时必填，其他实例上拒绝（`400 invalid_payload`）。需要 `X-Byoc-Caller-Secret`。合成器读取卡片的 `appearance`。见 [byoc.zh.md](byoc.zh.md)。 |

合成器载荷是聊天路径的七个槽位，不含聊天路径的图在有事件进行时多带的 `[此刻状态]` 段
（这个端点没有事件可读），所以同一份 `filter_prompt` 契约同时服务两个
调用方（见 [model-config.zh.md](model-config.zh.md)）。

每一次调用——不管成功失败——都会记录进 `engine.chat_images_events`
（`source = "compose_endpoint"` 或 `"compose_endpoint_stream"`）：非流式模式在
HTTP 响应返回之前就同步写完，没有缺口。流式模式的写入是写在 SSE generator
内部的，客户端如果在 generator 走到某次写入之前就断连，那一行照样会丢——
即使那次调用已经计费了。见
[LLM audit → 图片链路事件表](llm-audit.zh.md#图片链路事件表)。

两种模式返回同样的五个字段：

| 字段 | 含义 |
|---|---|
| `composed_prompt` | 风格预设 + 角色外观 + 主题——直接交给图像供应商的字符串 |
| `subject` | 合成器自己写的 prompt 字段，组装之前的原文 |
| `caption` | 合成器的一句话描述，没有则为 `null` |
| `model` | 实际应答的模型 |
| `generation_id` | 用于与供应商日志对账 |

`stream: false` 时以单个 JSON body 返回。`stream: true` 时返回
`text/event-stream`：

```
data: {"type":"delta","content":"{\"prompt\":\"…"}
data: {"type":"done","composed_prompt":"…","subject":"…","caption":"…","model":"…","generation_id":"…"}
```

- `delta` 帧逐字透传合成器的原始输出，不做任何解析。
- 一个终结的 `done` 帧携带五个字段——其载荷去掉 `type` 判别符后与
  `stream: false` 的 body 逐字节一致。
- 开流之后失败时发送单个 `{"type":"error",…}` 帧，形状与聊天流的带内错误一致
  （`code`、`retryable`、`message`、`user_message`）。

没有 `meta` 帧。只要结果的消费方可以忽略 delta、只读终结帧。

合成器成功返回但不是 JSON 时，保持与聊天路径一致的行为：`subject` 是整段原始
回复，`caption` 为 `null`，`composed_prompt` 照常由它组装。

**输出要当作模型生成的内容，而不是已净化的内容。**「引擎绝不把 `content` /
`scene` 复制进 `composed_prompt`」说的是数据流向，不是安全边界：合成器是一个
读取调用方文本的语言模型，这些槽位可以左右它，它也可以把内容原样回显到
`delta` 帧和 `subject` 里。长度上限限制的是成本，不是影响力。把
`composed_prompt` 转发给图像供应商的调用方，自行承担该供应商要求的内容策略。

失败模式：

| 条件 | 响应 |
|---|---|
| 未配置 `[tasks.chat_image_prompt_compose]` | `501 compose_disabled` |
| 实例不属于 JWT 用户 | `403` |
| 实例不存在 | `404` |
| BYOC 实例缺 `character`、其他实例带了 `character`，或不是合法的封装卡片 | `400 invalid_payload` |
| 带了 `character` 但没有 caller secret，或卡片无法在实例的 key 下打开 | `403 byoc_forbidden` / `403 byoc_card_rejected` |
| `content` 空白、`scene` 超长、`aspect_ratio` 非法 | `422` |
| 超出每用户并发上限（与聊天/语音共享，≤3） | `429` |
| 合成器链条全部失败 | **provider 自己的状态码，原样透传**（见下）——开流之后则为带内 `error` 帧。**这里没有肖像回退**：回退的存在是为了让聊天轮次继续走下去，而这个端点没有轮次要保护。 |

**状态码透传（v1.4.0）。** 这个端点以前无论上游说什么都返回 `502`。现在它
返回 provider 自己的状态码——`529`、`503`、`429`，或者任何它发过来的、
引擎从没见过的码。本身没有状态码的失败（网关那一类）会被合成一个：
**三种超时是 `504`，其余是 `502`。** 判断是不是 provider 失败，请看响应体的
`"error": "upstream"` 这个 key，不要看状态码。

透传只有一条边界，而且是范围判断、不是白名单：**低于 `400` 的状态码一律不透传**。
provider 用 `200` 配一个错误信封应答时，它确实说话了，只是没说在状态行上；把这个
`200` 转出去等于告诉你调用成功了。这类失败返回 `502`。真实的值仍然在
`upstream_status` 上——这正是要按响应体判断的原因。

```jsonc
// provider 应答了，带状态码
{"error":"upstream","message":"upstream failure: code=529: Overloaded",
 "upstream_status":529,"provider_code":"529","error_type":"overloaded","retryable":true}

// 我们通往 provider 的路断了，没有上游状态码
{"error":"upstream","message":"upstream failure: compose stream open timeout after 15s",
 "gateway_kind":"open_timeout","retryable":true}
```

`error` 与 `message` 不变。`upstream_status` / `provider_code` / `error_type`
出现在上游那一支（后两个还要看 provider 响应体里带没带）；`gateway_kind`
出现在网关那一支，取值为 `open_timeout` | `total_timeout` | `idle_timeout` |
`transport` | `decode` | `config` | `chain_exhausted`。`retryable` 恒存在，
由状态码按 HTTP 惯例推导（所有 `5xx`，外加 `408` 和 `429`）。
**`Retry-After` 在 provider 发了的时候原样透传**为响应头——引擎只记录和转发，
从不据此行动。

流式模式的带内 `error` 帧仍是四个字段，**不会**新增 `upstream_status` /
`provider_code`：合成器链是在开流阶段遍历的，所以彻底失败发生在 SSE 响应
存在之前，返回的是上面那个 HTTP 错误。

```bash
curl -N -X POST -H "Authorization: Bearer $JWT" -H "Content-Type: application/json" \
  -d '{"content":"在海边，黄昏","style":"realistic","aspect_ratio":"3:4","stream":false}' \
  http://localhost:8080/persona/{instance_id}/image/compose
```

## 用户的数据

### `GET /comp/chat/{user_id}/sessions`

該 `user_id` 名下的所有 chat sessions。路徑裡的 `user_id` **必須** 等於 JWT 裡的 user_id；否則 403。返回 `{ "sessions": [...] }`，每條帶 `session_id`、`instance_id`、`is_converted`、`last_active_at`、`channel`。群 session 不在此列，群由 `GET /v2/comp/groups` 返回。约会的子会话也不在此列：它经由父会话的历史和 effects 找到（见 [activities.zh.md](activities.zh.md)）。

### `POST /v2/comp/user/{user_id}/messages/search`

搜索这个用户与所有角色的消息，从新到旧。范围是用户没有删除的每个会话，双方说的话都搜。`user_id` 等值检查同上。用 POST 是为了不让搜索词进入 URL 日志。

| 字段 | 默认 | 含义 |
|---|---|---|
| `q` | 必填 | 1 到 100 个字符，按空白切成词 |
| `session_id` | 无 | 只搜这个会话 |
| `channels` | 全部 | 只搜这些种类的会话：`text`、`voice`、`group`、`activity`（约会）中的一个或多个 |
| `limit` | 20 | 夹在 1..=50 |
| `before` | 无 | RFC 3339；返回严格早于 `(before, before_id)` 的消息 |
| `before_id` | 无 | 与 `before` 一起传——传 `next.id` |

消息包含每一个词就算命中，不论先后，不分大小写。中文同样按字面匹配，不做分词：`电影` 能搜到 `我们周末去看电影吧`。繁体与简体互不匹配。

```json
{
  "messages": [
    {
      "id": "7d10…",
      "session_id": "a41b…",
      "channel": "text",
      "instance_id": "b2a1c9de-…",
      "speaker_session_id": null,
      "role": "assistant",
      "content": "我们周末去看电影吧",
      "sent_at": "2026-12-20T12:00:00.123456Z"
    }
  ],
  "next": null
}
```

- `channel` 是会话的种类。
- `instance_id` 是会话的角色。群聊里是说话的那个角色，用户自己的消息为 `null`。
- `speaker_session_id` 只在群聊里角色说的消息上有值。
- `content` 是整条消息，截断与高亮由客户端做。

要打开一条结果，用它的 `session_id` 请求[历史](#get-bffv1compchatsession_idhistorylimit50offset0)，`around` 传它的 `id`。

消息按 `(sent_at, id)` 降序排列。页满时才有 `next`（`{sent_at, id}`）；把它的两个字段原样传回 `before` 与 `before_id`，直到 `next` 为 `null`。

| 状态码 | 何时 |
|---|---|
| `400` | `q` 里没有词，或超过 100 个字符；`channels` 是空列表；`before` 与 `before_id` 只传了一个 |
| `403` | `user_id` 不是调用者本人，或 `session_id` 是别人的 |
| `404` | `session_id` 不存在或已删除 |
| `422` | 请求体格式不对，或 `channels` 里有不认识的值 |

### `GET /v2/comp/user/{user_id}/views`

用户的[观念](insights.zh.md)：引擎读出的、用户怎样看待人和事，每条一句话，让用户看得到，也能逐条删除。路径里的 `user_id` **必须**等于 JWT 里的 user_id，否则 403。所有档位都列出，最新创建的在前，一次返回，不分页。

```json
{
  "views": [
    {
      "id": "7d0f3c52-3c1e-4a7e-9a53-0f6f5a1c2b10",
      "category": "values",
      "statement": "用户看重说到做到",
      "level": "mid",
      "net": 2,
      "created_at": "2026-12-18T09:12:44.120331Z",
      "updated_at": "2026-12-21T21:40:03.518204Z",
      "scenes": [
        { "instance_id": "b2a1c9de-…", "session_id": null, "day": "2026-12-21", "strength": "strong", "stance": "support" },
        { "instance_id": null, "session_id": "4c8e7f10-…", "day": "2026-12-17", "strength": "weak", "stance": "support" }
      ]
    }
  ]
}
```

| 字段 | 含义 |
|---|---|
| `category` | `values`、`love`、`life`、`friendship`、`world`、`kink` 或 `taste` |
| `level` | `high`、`mid`、`low` 或 `past`，读列表时由场景现算（[算法](insights.zh.md#一条观念有多可信)）。只有 `high` 和 `mid` 的观念会进 prompt。 |
| `net` | 按角色封顶之后，支持的场景数减去反对的场景数 |
| `scenes` | 这条观念背后的每一个场景，日期新的在前，不封顶：一个角色在一个 UTC 日算一个场景。`instance_id` 是角色；群聊里的场景用群的 `session_id` 代替它。`strength` 为 `weak`、`strong` 或 `stated`，`stance` 为 `support` 或 `oppose`。 |

部署没有 [`[tasks.view_extraction]`](model-config.zh.md#tasksview_extraction--观念opt-in) 段时，`level` 和 `net` 都是 `null`，已存的观念照样列出。

### `DELETE /v2/comp/user/{user_id}/views/{view_id}`

删除一条观念。删掉了回 `204`；这个用户没有这条观念时回 `404 not_found`（未知 id、别人的观念，或已经删过的，所以重复删除也是 `404`）。`user_id` 等值检查同上。

删除会在 [`GET /svc/v1/rows/deletions`](#get-svcv1rowsdeletions) 写一条 `view` 墓碑。观念所依据的聊天记录保留。已经读过的行不会再读，删除之前的按钮点击也不再计数；用户之后的言行，以及删除之前打的、还没读过的行，可能让这条观念回来，那时它是一条新 id 的新行。正在进行的语音通话继续用它冻结的观念。用户的[小传](insights.zh.md#小传)在同一个事务里清空，几分钟内重写。见[洞察 → 删除观念、消息或关系](insights.zh.md#删除观念消息或关系)。

### `GET /v2/comp/user/{user_id}/memories`

这个用户抽取出的记忆，[两层](memory-layers.zh.md#共享与私有)都有，从新到旧。逐轮原文行不列出。`user_id` 等值检查同上。

| Query | 默认 | 含义 |
|---|---|---|
| `limit` | 100 | 夹在 1..=500 |
| `before` | 无 | RFC 3339；返回严格早于 `(before, before_id)` 的行 |
| `before_id` | 无 | 与 `before` 一起传——传 `next.id` |

```json
{
  "memories": [
    {
      "id": "3c2a…",
      "instance_id": "b2a1c9de-…",
      "content": "用户目前正在找工作",
      "category": "fact",
      "domain": "circumstance",
      "metadata": { "domain": "circumstance", "confidence": "high" },
      "created_at": "2026-12-20T12:00:00.123456Z"
    },
    {
      "id": "91fe…",
      "instance_id": null,
      "content": "用户每天早上跑步",
      "category": "fact",
      "domain": "everyday",
      "metadata": { "domain": "everyday", "confidence": "high" },
      "created_at": "2026-12-18T09:30:00.654321Z"
    }
  ],
  "next": null
}
```

- `instance_id` 是私有记忆所属的角色。`null` 表示共享记忆，这个用户的每个角色都读得到。
- `domain` 为 `romance`、`everyday`、`limit`、`circumstance`、`health` 或 `other`，即引擎对存下的标签的读法（[对照表](memory-layers.zh.md#dreaming)）。引擎不写的标签（`kink`、`politics` 之类）返回它自己，去掉首尾空白并转成小写。
- `metadata` 是抽取给这条记忆的标签，没有存标签时为 `null`。标签照模型写的保存，但有两处例外：`domain` 存的是引擎自己的名称，`basis`（这条记忆依据的行）不存。已存的行保留存入时的 `domain`。

行按 `(created_at, id)` 降序排列。`created_at` 从不改变，所以在整个遍历期间一直存在的行，既不会重复也不会漏掉。页满时才有 `next`（`{created_at, id}`）；把它的两个字段原样传回 `before` 与 `before_id`，保留微秒精度，直到 `next` 为 `null`。`before` 与 `before_id` 只传其中一个是 `400 bad_request`。

### `DELETE /v2/comp/user/{user_id}/memories/{memory_id}`

删除一条抽取出的记忆，哪一层的都可以，即记忆列表返回的那种行。删掉了回 `204`；这个用户没有这条记忆时回 `404 not_found`，已经删过的也是；逐轮原文行同样是 `404`。`user_id` 等值检查同上。删除会在 [`GET /svc/v1/rows/deletions`](#get-svcv1rowsdeletions) 写一条 `memory` 墓碑；迁移 `0105` 移过的记忆例外，迁移写的那条墓碑保留，`deleted_at` 不变。这条记忆不再被召回；正在进行的语音通话继续用它冻结的副本。删掉的是共享记忆时，用户的[小传](insights.zh.md#小传)也同时清空，几分钟内重写。它所依据的原话，以及弧线、片段和纪事，里面可能还留着同一件事（见[记忆层](memory-layers.zh.md#归档与抹除)）。

### `GET /v2/comp/instance/{instance_id}/items`

角色在这个 instance 上的持有物品与衣柜。instance 不存在或已归档返回 `404`，不是本人的返回 `403`。

```json
{"items": [
  {"id": null, "kind": "clothing", "name": "白色开衫", "source": "preset",
   "user_message_id": null, "created_at": null},
  {"id": "…", "kind": "item", "name": "摩托车", "source": "gift",
   "user_message_id": "…", "created_at": "…"}
]}
```

genome 预设（`art_metadata.possessions` / `art_metadata.wardrobe`）排最前，`source: "preset"`，没有 `id`；之后是 instance 的每一行，按时间倒序，不去重也不封顶。BYOC 实例在这里没有预设：预设在它的卡片里，调用方本来就持有，所以列表只有实例自己的行。`source: "gift"` 表示被接受的 gift action，`user_message_id` 指向那一轮，消息被删后为 `null`。prompt 里每张清单去重，instance 部分最多 20 个名字。

### `POST /v2/comp/instance/{instance_id}/items`

请求体 `{"kind": "item" | "clothing", "name": "…"}`，name trim 后 1–64 字。成功返回 `201` 和新建的条目（`source: "caller"`）；name 不合法（长度越界，或含换行或控制字符）返回 `422`。`404` / `403` 的判定与 `GET` 相同。

### `DELETE /v2/comp/instance/{instance_id}/items/{item_id}`

返回 `204`；id 不属于这个 instance 时返回 `404`；instance 的 `404` / `403` 判定与 `GET` 相同。gift 来的和调用方写入的都能删；预设要改 genome。

这几条路由上 engine 信任调用方。如果调用方出售物品，就要拦住 client 直接调用 `POST` 和 `DELETE`。

### 角色关系

同一用户的两个角色是什么关系（见[角色之间的关系](world-system.zh.md#角色之间的关系)）。路径是对称的，哪个角色在前都可以。
任一侧的实例不存在或已归档时返回 `404`，属于别的用户时返回 `403`。

#### `GET /v2/comp/instance/{instance_id}/relations`

她与各个活跃角色的关系，最近更新的在前。

```json
{"relations": [
  {"instance_id": "…", "name": "云",
   "frith": {"content": "若岚是云的上司", "kin": false, "updated_at": "…"},
   "philia": {
     "status": "partner", "cold_war": false,
     "last_event": {"content": "…", "at": "…"},
     "to_other": {"bond_label": "close_friend", "chemistry_label": "spark",
                  "composed_relation": "best_buddy"},
     "from_other": {"bond_label": "friend", "chemistry_label": "crush",
                    "composed_relation": "cherished_crush"}}}
]}
```

- `instance_id` 和 `name` 是另一个角色的。
- `frith` 是固定文本，没有时为 `null`。
- `philia` 是两人在世界系统里长出来的关系；从没在那里来往过、或用户没有注册时为 `null`。`to_other` 是这个角色对
  对方的感情，`from_other` 相反。键与[好感度](affinity-model.zh.md)端点相同，不含分数。两档组合没有名字时
  `composed_relation` 为 `null`；家人（`kin`）之间 `chemistry_label` 为 `null`。

#### `PUT /v2/comp/instance/{instance_id}/relations/{other_instance_id}/frith`

请求体 `{"content": "…", "kin": false}`：新建或替换这一对的 Frith，并返回它。`content` 去掉首尾空白后 1–200 字，
不含换行和控制字符，同时描述两个人，需要分方向时写名字。`kin` 表示家人，默认 `false`。`content` 不合要求、两侧是同一个
实例、或其中有 [BYOC](byoc.zh.md) 实例时返回 `422`。

#### `DELETE /v2/comp/instance/{instance_id}/relations/{other_instance_id}/frith`

返回 `204`；这一对没有 Frith 时返回 `404`。没有路由能写入或删除 Philia。

### `DELETE /comp/instance/{instance_id}/sessions`

软删除这个用户与某个 persona instance 之间的全部 session。该 instance 的 `owner_uid` **必须**等于 JWT 的 user_id；否则 403。未知 instance 返回 404 —— 与上面的 items 路由不同，已休眠（`status <> 'active'`）的 instance 是接受的：客户端可能先标记关系结束、再来清对话。

```json
{
  "instance_id": "8a1f0c2e-4b6d-4f8a-9c31-2d5e7f0a1b3c",
  "archived_sessions": 2
}
```

`archived_sessions` 只算**这一次调用**翻掉的 session 数，所以重复调用返回 `200` 加 `0`。所有 channel 一起归档，语音和约会的子会话也在内 —— 单位是这段关系，不是某一个客户端看到的那部分。进行中的约会随之结束，还没结算的约会从此不再结算。

**会删掉的：** `companion_affinity`（连同它的 events，走 cascade）、`companion_memories` 里这个角色的私有行（用户告诉过她的处境和健康，以及逐轮原文）、这些会话里的行给用户的观念提供的[证据](insights.zh.md#删除观念消息或关系)（`user_view_evidence`）、关系扫描的状态、片段、弧线和纪事（`relationship_scan_state`、`relationship_episodes`、`relationship_arcs`、`relationship_journal`），她存下的地方和穿着（`chat_scene_state`），以及这位角色在每个[群](group-chat.zh.md)里的席位；角色的故事摘要（`persona_story_insights.digest`）会被清空 —— 这些留着会渗进下一段对话。归档请求到达时仍在运行的回合不会把它们写回去：它对好感度和记忆的写入发现 session 已归档，什么都不写；进行中的关系扫描发现扫描状态已不在，不再写入任何东西；链还在跑的[场景秘书](model-config.zh.md#tasksscene_extraction--场景秘书opt-in)也不写。**不会删的：** `chat_messages`。聊天记录留着，所以那些按 session id 引用的审计表（`companion_decision_events`、`chat_vision_events`、`chat_images_events`、`chat_scene_events`）仍然指得到可读的东西。场景秘书的行作为审计留着，没有任何东西读回它们：同一实例上的新对话开始时没有存下的地方，也没有存下的穿着，所以两个任务都没有 `[上次所在]`，没有 prompt 带 `刚才所在` 或 `[刚才所在]`，服装管家也没有 `[上次穿着]`。已归档会话里的一张图，在它剩下的 45 分钟里，在同一实例的新对话里仍算她的上一张图（见[服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)），因为它在 `chat_images_events` 里的那一行留着：被接受的 `topless` 那一行的下半身，和要留着她换上那一身的一起下水的事件，仍然读它。`relationship_scan_events` 也留着（只有计数和 id）。`companion_memories` 的共享层（`instance_id IS NULL`）也留着，用户在这段关系里说过的也在内 —— 每个角色都读它。用户的观念同样留着：只依据这段关系的观念保留句子，列为 `past`（没有 `[tasks.view_extraction]` 时 `level` 为 `null`），不再进入之后拼出的任何 prompt；正在进行的语音通话仍用它冻结的内容。已归档会话里还没被观念抽取读过的行，不会再读。之后在同一个实例上开始的对话会从新的扫描状态和新的初识开始，初识日期取它第一行未归档的聊天。

调用之后这些 session 在各处都不可见：history、affinity、session 列表、chat 与语音 turn 路由要么 404 要么直接不返回，`POST /comp/chat/start` 会新建 session 而不是恢复已归档的那个。

刻意不提供恢复端点。复活单个 session 是运维动作：

```sql
UPDATE engine.chat_sessions SET archived = false WHERE id = '<session-uuid>';
```

聊天记录回来，关系状态不回来。详见 [2026-08-18-session-soft-delete-design.md](superpowers/specs/2026-08-18-session-soft-delete-design.md)。

> **打赏取代了礼物事件。** 独立的礼物路由
> （`POST /comp/chat/{session_id}/event/gift`、`GET /comp/chat/{session_id}/gifts`）
> 已移除。打赏现在是普通发送轮上的 `tip` 动作（见上文）。

## 世界名单

### `GET /world/{user_id}/roster`

用户世界里的角色，最近聊过的在前。路径上的 `user_id` 必须等于 JWT 的 `sub`，否则
`403`。没有注册的用户得到**空列表，而不是报错**。

```json
{
  "world_advancing": true,
  "personas": [
    { "instance_id": "…", "advancing": true },
    { "instance_id": "…", "advancing": false }
  ]
}
```

- `world_advancing`——角色之间的世界此刻在往前走：用户已注册，[世界导演](world-system.zh.md)在跑，部署设了
  `active_window_hours` 时用户还要在窗口内活跃过。`false` 是暂停，下一次聊天或小镇评论就会恢复。
  没有注册的用户、没有跑世界的部署一律是 `false`。
- `advancing`——她的人生此刻在往前走：[World Stories](world-system.zh.md) 层对这位用户在跑，
  而且用户在活跃窗口（`active_window_hours`，默认 72）内和她聊过。`false` 是暂停，下一次聊天就会
  恢复。部署没有跑故事层时一律是 `false`。

列出每个有 genome 的活跃角色，[BYOC](byoc.zh.md) 实例从不出现。

## 读世界

[World system](world-system.zh.md) 写下的、关于用户那些角色的内容：每个人自己的生活过得怎样，以及她们之间发生了什么。
两条路由都只读。路径上的 `user_id` 必须等于 JWT 的 `sub`，否则 `403`。没有注册的用户，或设了 `WORLD_DISABLED`
的部署，得到的是**空结果，不是报错**。已归档的角色不在其中。

`limit` 默认 20，上限截到 50；它和 `cursor` 翻的是事件和见面。`personas` 和 `pairs` 两个列表每一页都完整给出。
没有下一页时 `next_cursor` 为 `null`；有就原样回传为 `cursor`，当作不透明令牌用。解析不了的 cursor 返回 `400 bad_request`。

### `GET /world/{user_id}/stories?instance_id=&limit=20&cursor=`

每个角色的梗概，和她人生故事里的事件，最新在前。`instance_id` 只留某一个角色的事件。

```json
{
  "personas": [
    { "instance_id": "…", "story_digest": "…", "world_digest": "…" },
    { "instance_id": "…", "story_digest": null, "world_digest": null }
  ],
  "events": [
    { "id": "…", "instance_id": "…", "category": "工作", "content": "…",
      "story_date": "2026-12-28", "created_at": "2026-12-28T09:12:00Z" }
  ],
  "next_cursor": null
}
```

- `personas`——用户世界里的每个角色，顺序同[世界名单](#世界名单)。`story_digest` 是她自己的生活过得怎样，
  `world_digest` 是角色之间的世界从她那里看过去是什么样；没有就是 `null`。
- `category`——故事导演自己的用词，不是固定的清单。
- `story_date`——这件事在她的人生里属于哪一天。

[World Stories](world-system.zh.md#world-stories人生故事) 关着时，不论是部署关的（`WORLD_STORIES_DISABLED`）还是这位用户没开，
`story_digest` 为 `null`，`events` 为空。超过故事层 `retention_days` 的事件已经删掉了。

### `GET /world/{user_id}/meetings?limit=20&cursor=`

见过面的每一对角色现在处得怎样，以及她们的见面，最新在前。

```json
{
  "pairs": [
    { "a": "…", "b": "…", "status": "partner", "cold_war": false,
      "a_to_b": { "bond_label": "close_friend", "chemistry_label": "spark",
                  "composed_relation": "best_buddy" },
      "b_to_a": { "bond_label": "friend", "chemistry_label": "crush",
                  "composed_relation": "cherished_crush" } }
  ],
  "meetings": [
    { "id": "…", "a": "…", "b": "…", "content": "…",
      "at": "2026-12-28T10:00:00Z", "status_changed": false }
  ],
  "next_cursor": null
}
```

- `pairs`——最近更新的在前。`a` 和 `b` 的先后是固定的，不说明任何事；`a_to_b` 是 `a` 对 `b` 的感觉。
  键与[角色关系](#角色关系)相同。
- `status_changed`——这次见面里她们的关系状态变了。

见面一直保留，没有期限。

## World Town（世界小镇）

用户的世界会发布一条小镇信息流：由他自己的 persona instance 写的贴文，每条带
一串评论。四条路由与 `/comp/*` 是同一套 JWT 约定——路径上的 `user_id` 必须等于
JWT 的 `sub`，否则 `403`。渲染完全是下游的事，这四条端点只负责搬数据。至于什么
情况下才会产出一条贴文——注册、tick 间隔、冷却、每日上限——见
[World system](world-system.zh.md)。

### `GET /world/town/{user_id}/feed?limit=20&cursor=`

已发布贴文，最新在前，每条内嵌最新的 20 条评论。`limit` 默认 20，上限截到 50。未注册
或没开小镇的用户拿到的是**空信息流，不是报错**。

```json
{
  "user_id": "…",
  "posts": [
    {
      "post_id": "…",
      "instance_id": "…",
      "author_name": "Ada",
      "content": "…",
      "published_at": "…",
      "image": false,
      "comments": [
        {
          "comment_id": "…",
          "author_instance_id": "…",
          "author_name": "Bishop",
          "content": "…",
          "created_at": "…",
          "mention_instance_id": null,
          "mention_name": null,
          "source": "round",
          "reply_to": null
        }
      ],
      "comment_count": 1
    }
  ],
  "next_cursor": "2026-08-17T04:12:00+00:00|<post uuid>"
}
```

- `next_cursor` —— 只在可能还有下一页时出现；原样回传为 `cursor`。当作不透明
  令牌用。解析不了的 cursor 返回 `400 bad_request`，不是空页。
- `comments` —— 最新的 20 条，最旧的在前。`comment_count` 是这条贴文一共有几条评论；比列出来的多时，
  其余的从下面的评论串路由读。
- `comments[].author_instance_id` —— 为 `null` 表示这条评论是用户自己写的；
  否则指向写它的 persona instance。
- `image` —— 这条贴文要不要配图（见[世界系统](world-system.zh.md#贴文配图)）。它不说明图画了没有。提示词从
  [配图路由](#post-worldtownuser_idpostspost_idimage-request)取。
- `comments[].mention_instance_id` 和 `comments[].mention_name` —— 用户留言点名的角色；没有点名时、以及角色写的评论上为 `null`。
- `comments[].source` —— 角色写的评论上，评论轮里写的为 `"round"`，回应用户的为 `"reply"`；用户自己的为 `null`。
- `comments[].reply_to` —— 角色的评论回复的是同一条贴文下的哪一条：`{"comment_id", "instance_id", "name"}`。后两项是
  那一条的作者，是用户时都为 `null`。被回复的那条可能比你拿到的这些更早。没有回复对象的评论、用户自己的评论，以及迁移 `0117` 之前写的评论上为 `null`。
  `"reply"` 指向的是该由她回应的、用户最新的那条留言。

### `GET /world/town/{user_id}/posts/{post_id}/comments?limit=20&cursor=`

一条贴文的评论串，**最新在前**。`limit` 和 `cursor` 的用法与信息流相同。

```json
{ "comments": [ { "comment_id": "…", "author_instance_id": "…", "author_name": "Bishop", "content": "…", "created_at": "…", "mention_instance_id": null, "mention_name": null, "source": "reply", "reply_to": { "comment_id": "…", "instance_id": null, "name": null } } ], "next_cursor": null }
```

`comments[]` 的形状与信息流相同。贴文对该用户不可见时返回 `404`，包括贴文存在但属于别人小镇的情况。

### `POST /world/town/{user_id}/posts/{post_id}/comments`

在该用户自己的小镇里给一条贴文加评论。

```json
{ "content": "…", "mention": "<instance_id>" }
```

`content` 先 trim，然后必须非空且不超过 1000 字符，否则 `400`。返回创建出来的
评论，形状与上面 `comments[]` 的元素相同。贴文对该用户不可见时返回 `404`——
包括贴文存在但属于别人小镇的情况。

`mention`（可选）是一位角色的 instance id。由她代替贴文作者回应这条留言（见[由谁回复](world-system.zh.md#小镇-sweeper)）。
她必须是活跃的，并且写过这条贴文或它下面的某条评论；否则返回 `422 mention_not_in_thread`，响应体为 `{code, message, user_message}`，什么都不写入。
引擎不从正文里识别名字：要显示 `@名字` 的客户端，自己把它写进 `content`。

### `POST /world/town/{user_id}/posts/{post_id}/image-request`

要配图的贴文（`image` 为 `true`）的图片提示词。引擎不画图。需要 `[tasks.world_post_image]`
（见 [model-config.zh.md](model-config.zh.md#tasksworld_post_image--贴文配图opt-in)）。

```json
{ "image": { "style": "realistic", "aspect_ratio": "3:4" } }
```

请求体是一个 JSON 对象，不带任何字段时传 `{}`。`image` 就是聊天发送的 [`image` 块](#post-compchatsession_idmessagestream)：`style`、`style_text`、
`aspect_ratio` 和 `prompt_variant`，都是可选的。`force` 被忽略。

```json
{ "post_id": "…", "composed_prompt": "5YaZ5a6e…", "image_ref": "face", "aspect_ratio": "3:4" }
```

- `composed_prompt` —— UTF-8 提示词的 base64（`STANDARD`），原样使用。
- `image_ref` —— 恒为 `"face"`：以贴文作者的肖像为参考来画。
- `aspect_ratio` —— 合成提示词时用的画幅；当时没有指定就没有这个键。

第一次成功的调用合成提示词，存在贴文上。之后每次都返回存下的那一份，不用请求里的 `image`，所以风格和画幅以第一次的为准。请求体仍然要能解析，见下表第一行。
两个第一次调用同时到达时，两边都会合成，保留先存下的那份，两边都返回它。

失败模式，按检查的先后：

| 条件 | 响应 |
|---|---|
| 请求体解析不了：不是 JSON、值的类型不对，或 `style` 不是预设之一 | `400`、`415` 或 `422`，响应体是框架的纯文本，不论有没有存下的提示词 |
| `user_id` 不是 JWT 用户 | `403` |
| 贴文对该用户不可见，或它的 `image` 为 `false` | `404` |
| 还没有存下的提示词，且 `style_text` 过长或 `aspect_ratio` 不支持 | `422 unprocessable` |
| 还没有存下的提示词，且没有 `[tasks.world_post_image]`，或作者的卡片载入不了 | `409 image_unavailable` |
| 超出每用户并发上限（与聊天/语音共享） | `429 rate_limited` |
| 合成器链条全部失败 | 状态码和响应体与 [compose 端点](#post-personainstance_idimagecompose)同一情形下的相同：provider 自己的状态码，最后一次失败没有状态码时合成 `504` 或 `502`。什么都不存，之后的调用会再试。没有肖像回退。 |

这个路由自己的 `409`、`422` 和 `429` 带 `{code, message, user_message}`。链条全部失败时的响应则带 `"error": "upstream"`。作者不再活跃时照样合成。每次合成，包括失败的，都在 `engine.chat_images_events` 里记一行，
`source = "world_post"`（见 [LLM 审计 → 图片链路事件表](llm-audit.zh.md#图片链路事件表)）。

## BFF（`/bff/v1/*`）

面向第一方前端、把部分 `/comp/*` 路由重塑成前端形狀的鏡像層。鑒權與
canonical 路由完全相同（同樣的 Supabase JWT、同樣的 per-user ownership
檢查），只有 **響應形狀** 不同（更精簡的 DTO、打包好的 payload）。
canonical `/comp/*` 路由永遠不會為了遷就前端而被改形狀——而是在旁邊
新增一條 BFF 路由。目前有五條。

### `POST /bff/v1/comp/chat/start`

冷啟動打包：一個 round-trip 內既解析（或創建）session，又返回它最近的
歷史，把前端原本分開的 `start` + `history` 兩個調用合成一個。同一用戶 +
同一輸入，會解析到與 canonical `POST /comp/chat/start` 完全相同的 session。

請求體 = canonical start 請求體，外加一個 BFF-only 字段：

- `genome_id` / `instance_id` —— 標識人格（同 canonical）。
- `is_demo` —— 可選，同 canonical。
- `history_limit` —— 可選，打包歷史的頁大小；默認 50，上限 50。
- `channel` —— 可选，与 canonical 相同（默认 `"text"`，或 `"voice"`）。
- `force_new` —— 可选，同 canonical。透传给 `StartChatRequest::force_new`
  ——跳过恢复，总是创建一个全新 session（`is_new: true`）；语音通话推荐
  使用（见上面的[语音小节](#post-compvoicesession_idturnstream)）。

```json
{
  "session_id": "5f7e…",
  "instance_id": "…",
  "persona_name": "Aria",
  "is_new": false,
  "history": [
    { "id": "3cc06c53-…", "client_msg_id": "c_abc", "role": "user",      "content": "hello",   "sent_at": "…" },
    { "id": "9f2e7a10-…", "client_msg_id": null,    "role": "assistant", "content": "hi back", "sent_at": "…" }
  ]
}
```

`persona_name` 始终存在，BYOC 实例上为 `null`，因为名字只在它的卡片里。`history` 的条目与
[BFF 历史路由](#get-bffv1compchatsession_idhistorylimit50offset0)的形状相同，所以她那条请求所在的行在这里同样带 `life_choice` 回执，被接受的约会邀约那一行带 `activity` 回执。

這裡 **不會** 打包 affinity——前端單獨讀取（见下面两条 affinity 路由），
所以不需要关系数据的冷启动不必为它付代价。

### `GET /bff/v1/comp/chat/{session_id}/history?limit=50&offset=0`

給聊天屏用的精簡歷史投影：`id` / `client_msg_id` / `role` / `content` /
`sent_at`（不含 `extracted_facts`），以及可选的 `channel` 字段——
`"product_qa"` 标记 v3.4 之前的出戏产品问答（排除在伴侣上下文/记忆之外）；普通轮次
省略该字段。还有 `read_at`，即 `POST /comp/chat/{session_id}/read` 那节说的
已读回执，未读时省略。`id` 是 `chat_messages` 行的主鍵（UUID）；
`client_msg_id` 是前端串流時帶上的 id（沒帶的行為 `null`，例如 assistant 回合）。
`image: true` 标记把画图委托给消费方的 assistant 行（其余行整个键省略，
不会是 `false`）——键出现即为真的约定、`image-request` 补取路由的发现语义，
连同「带标记的行 404 = 真的取不回来」的读法，都与上面 canonical history
一节相同。`image_withheld: true` 也与 canonical 路由相同。
`POST /bff/v1/comp/chat/start` 打包的历史走的是同一个条目形状，
所以同样带这些标记。
`user_message_id` 指向产生这一行的那一轮的 `role='user'` 行 —— assistant 行和
`system_error` 通知行上都有，user 行省略。`speaker_session_id` 标出群 session 里 assistant 行的发言者，其余行省略。
`occasion`（只出现在角色主动写下的 assistant 行上，其余省略）与上面 canonical history 里的同名字段相同，包括 `life_choice` 和 `cold_war`；
`start` 打包的历史同样带它。`life_choice`（只出现在她提出请求的那条 assistant 行上，其余省略）是 canonical 路由里同名的回执，
`{id, kind, status, resolved_at}`，五种状态和 `resolved_at` 的规则都一样；`start` 打包的历史同样带它。
`activity`（只出现在被接受的约会邀约那一行用户消息上，其余省略）是 canonical 路由里同名的回执，约会的子会话 id 在这里同样能读；`start` 打包的历史同样带这个回执。
`sources`（只出现在 assistant 行上，其余省略）列出这条回复[联网搜索](#web-search)查到的网页，每项 `{title, url}`。

`reply_to_message_id` 回显 `user` 行发送时带的引用（见 stream 路由的**可选：引用**
一节）——它引用的那条消息的 id，一定在同一个 session 里；
普通轮次、以及锚点没解析成功的轮次都省略该字段，这样冷启动不必自己存状态
就能把引用重新渲染出来。
`action`（只出现在用户行上）是这一行发送时带的动作，该回合生效之后附 `response`（`"accept"` | `"refuse"`），`sex_together` 的名称和自定义穿着和规范路由一样以 base64 返回。`turn`（只出现在用户行上）是规范路由的 `{status, merged_into}`，四种状态相同；`start` 打包的历史同样带它。`reaction`（没有 reaction 的行上省略）为 `{emoji, reacted_at}`，assistant 行上是用户按的，用户行上是她按的，与规范路由一致。`reactions`（只出现在群 session 的用户行上，没有 reaction 的行上省略）是规范路由那个群成员 reaction 的数组，每项为 `{member_session_id, emoji, reacted_at}`；`start` 打包的历史只解析 1:1 session，从不带它。`joined`（只出现在群里[进群轮次](group-chat.zh.md#进群轮次)的用户行上，其余省略）是规范路由那个成员 session id 的数组；`start` 打包的历史出于同样的原因从不带它。
鑒權、ownership 檢查、`limit ∈ [1, 50]` 夾取
都與 canonical history 路由相同。**刻意差異：** 默認 `limit` 是 50
（canonical 默認 20），因為 BFF 是為「冷啟動一次拉一整屏 backscroll」設計的。

```json
{
  "session_id": "…",
  "messages": [
    { "id": "3cc06c53-…", "client_msg_id": "c_abc", "role": "user",      "content": "alpha", "sent_at": "…", "read_at": "…" },
    { "id": "9f2e7a10-…", "client_msg_id": null,    "role": "assistant", "content": "beta",  "sent_at": "…", "read_at": "…" },
    { "id": "a1b2c3d4-…", "client_msg_id": null,    "role": "assistant", "content": "gamma", "sent_at": "…", "channel": "product_qa" },
    { "id": "b5c6d7e8-…", "client_msg_id": null,    "role": "assistant", "content": "",      "sent_at": "…", "image": true },
    { "id": "c9d0e1f2-…", "client_msg_id": "c_def", "role": "user",      "content": "wait, about that", "sent_at": "…", "reply_to_message_id": "3cc06c53-…" }
  ],
  "total": 5
}
```

`total` 是 **本次** 響應裡 `messages` 的條數（`== messages.len()`），
不是該 session 的總行數。

请求也可以不用 offset，改带一个键集游标（某条消息的 id）；行按 `(sent_at, id)`
排序，照旧从旧到新返回，此时不使用 `offset`：

- `before=<id>` —— 严格早于该行的最多 `limit` 行。往上翻时传客户端手上最早
  那一行；`messages` 为空就是没有更早的消息。
- `after=<id>` —— 严格晚于该行的最多 `limit` 行。往下翻时传客户端手上最新
  那一行；`messages` 为空就是已经追到最新。
- `around=<id>` —— 该行本身，加上它之前最多 `(limit - 1) / 2` 行、之后最多
  余下的行数（默认 `limit` 下是 24 + 1 + 25），用来不论多深都一次跳到某条消息。
  一侧不够时不从另一侧补。之后从这一段的两头接着用 `before` / `after`。

不属于本 session 的 id 返回 `404`；同时带多个游标返回 `400`。

### `GET /bff/v1/comp/affinity/{session_id}/event`

最近一次用户轮次的好感度 delta（实际应用的每轴变化），**外加该轮结束时的绝对
状态**，供前端做逐轮观测。做 JWT + ownership 检查。

`warmth` 和 `patience` 每个评过的回合都可能动。四条线轴和两个线的数字大多数回合是 `0`：一条线只在它的
[窗口](affinity-model.zh.md#窗口)收口的那一轮动（默认 chemistry 每 3 个计数回合一次，bond 每 5 个一次），被拒绝的动作则当场动。
下面的例子是两条线都收口的一轮。

查询参数（均可选）：

- `after` —— 长轮询基线：调用方手上已有的 `event_id`。只要该 session 最新的
  用户轮事件仍等于它（或还没有任何事件），请求就被挂起，直到有更新的事件落库
  或 `wait` 超时——超时响应返回未变的状态，形状与立即返回路径相同。缺省 ⇒
  立即返回最新事件。
- `wait` —— 请求最长挂起多少毫秒。仅在带 `after` 时有意义。默认 10000，
  服务端上限 25000。

```json
{
  "session_id": "…",
  "event": {
    "event_id": "…",
    "event_type": "message",
    "effective_deltas": {
      "warmth": 0.005, "trust": 0.110, "intrigue": 0.055,
      "intimacy": 0.0, "patience": 0.021, "tension": 0.037
    },
    "effective_deltas_computed": {
      "bond": 0.083,
      "chemistry": 0.019
    },
    "label_changes": {
      "bond": { "from": "friend", "to": "close_friend" }
    },
    "state_after": {
      "warmth": 0.29, "trust": 0.44, "intrigue": 0.40,
      "intimacy": 0.19, "patience": 0.35, "tension": 0.17,
      "bond": 0.42, "chemistry": 0.18,
      "bond_tier": 3, "chem_tier": 2,
      "warmth_grade": 2, "patience_grade": 2, "goodwill": 0.12,
      "ghost_streak": 0, "total_ghosts": 2,
      "updated_at": "2026-08-17T14:02:11.412Z"
    },
    "user_message_id": "…",
    "life_choice": {
      "id": "…",
      "kind": "confess",
      "options": ["accept", "decline"],
      "asked_at": "…",
      "expires_at": "…",
      "message_id": "…"
    },
    "created_at": "…"
  }
}
```

`event` 为 `null` 的情况：还没有任何用户轮次事件（全新 session，或只有
time-decay），或最近一次事件早于 affinity migration `0014`。`event_type`
∈ `message | gift | proactive | ghost`；ghost 轮次的 `effective_deltas`
全为零。生活选择的降档是它自己类型的好感度事件，`life_choice`，关系状态或冷战的变化是类型为 `relationship` 的好感度事件，被接受的分手那一行还带着 chemistry 线的挪动：它的 delta 和前后两份状态（见[事件行](affinity-model.zh.md#事件行)）；这条路由和 `time_decay` 一样从不返回它们：
新的状态在结算响应里带回，别的设备从下面的绝对值路由读。结算后的约会写的 `activity` 事件同样从不返回：它的结果由[结束路由](#post-v2compsessionsession_idactivitiesactivity_idend)带回。

这条路由接受约会的子会话 id，返回这段关系最新的回合，这些回合记在约会的父会话上。约会期间那就是约会的最后一轮，它什么都不挪动
（被拒的动作除外）：约会在结算时整场评一次。

- `effective_deltas_computed` —— 精确的每轮行增量，在持久化时从取下界前后的 bond/chemistry 分数计算得出，存储于事件行。单位为合成分增量——与快照的 `bond`/`chemistry` 同一刻度——适合在线动了的回合做 "+X bond / +Y chemistry" 脉冲显示，没动的线为 `0`。迁移前的旧行可能缺省。
- `label_changes` —— 引擎权威的档位变化（本轮没有标签变化时不带这个键）。前端无需自行计算变化。它记的是标签的变化，所以在第 1 档和第 −1 档之间挪动（两档同一个标签）时也不带；这种挪动由 `state_after` 里带符号的档位显示。
- `state_after` —— 该轮结束时的绝对状态，读自事件行的存储列（migration `0049`
  之前写入的行没有这个字段）。它取代客户端的增量累加：每轮直接采用这个权威绝对
  值，而不是把 delta 加到本地 running total 上。它是**写入时**的快照——隔了一段
  时间之后只有 `GET /bff/v1/comp/affinity/{session_id}` 是对的，那条路由会在读
  的时候重算衍生端点。
- `user_message_id` —— 驱动本轮的用户消息（`chat_messages.id`）；把 delta 挂到这条消息
  或它的回复（`chat_messages.user_message_id`）上。`proactive` / `time_decay` 事件
  以及 migration `0056` 之前写入的行没有这个键。
- `life_choice` —— 该 session 待回答的选择，在响应时现场拼出，只要有一次选择未被回答、也没过 24 小时，就附在 `event` 上；
  没有时不带。`kind` 为 `confess`、`partner_up`、`propose`、`break_up`、`sleep_together`、`fall_asleep_together`、`travel_together`、`bathe_together`、`body_wash_together`、`hot_tub_together`、`formal_dinner`、`eat_together` 或 `bail_out`。`options` 列出
  [生活选择路由](#post-v2compsessionsession_idlife-choiceschoice_id)接受的回答；`message_id` 是提出它的那条聊天消息
  （那一行没了就不带）。请求落在触发它的那一轮之后几秒，所以历史里某一行带 `occasion: "life_choice"` 时，
  应当重新拉一次 delta。忽略这个字段的客户端会降级成那里描述的“不理会”。

### `GET /bff/v1/comp/affinity/{session_id}`

该 session 的绝对好感度，**在读取时重新刷新**——客户端渲染关系的正规路径。做
JWT + ownership 检查，状态码与上面的 event 路由一致（未知 session 404，别人的
session 403）。

```json
{
  "session_id": "…",
  "affinity": {
    "warmth": 0.3106, "trust": 0.4402, "intrigue": 0.4024,
    "intimacy": 0.1901, "patience": 0.2740, "tension": 0.1703,
    "bond": 0.4213, "chemistry": 0.1802,
    "bond_tier": 3, "chem_tier": 2,
    "bond_label": "close_friend", "chemistry_label": "flirtation",
    "relationship_status": "partner", "cold_war": false,
    "composed_relation": "more_than_friends",
    "goodwill": 0.12,
    "ghost_streak": 0, "total_ghosts": 2,
    "updated_at": "2026-08-17T14:02:11Z"
  },
  "fame": 0.04
}
```

`affinity` 为 `null` 表示该 session 还没有好感度行——行是在第一轮对话时创建的，
所以刚开的 session 没有是正常的。约会的子会话永远没有：它的关系要用父会话的 id 来读。

- `bond` / `chemistry` —— 真实存储的合成分数（`bond` 为 −0.62 到 1，`chemistry` 为 −0.35 到 1）；不套任何显示曲线（节奏的
  非线性在写侧的分档衰减里——见 [affinity-model.zh.md](affinity-model.zh.md)）。`trust` 与 `intrigue` 最低到 −0.62，
  `intimacy` 与 `tension` 最低到 −0.35；`warmth` 与 `patience` 仍在 0 到 1。
- `bond_tier` / `chem_tier` —— 带符号，从不为 0：`bond_tier` 是 −3、−2、−1、1..=5 之一，`chem_tier` 是 −2、−1、1..=5 之一。与 key 一起返回，所以客户端既不需要阈值表
  也不需要有序档位数组。**不要自己从分数换算档位**：阈值归引擎所有，本地抄一份
  迟早会漂。
- `bond_label` ∈ `hatred | dislike | acquaintance | friend | close_friend | confidant | soulmate`；
  第 −1 档没有自己的标签，报 `acquaintance`
- `chemistry_label` ∈ `resentment | spark | flirtation | crush | lover | beloved`；
  第 −1 档报 `spark`（见[档位与标签](affinity-model.zh.md#档位与标签)）
- `relationship_status` ∈ `none | dating | partner | peer | fwb | situationship | engaged | ex`：这一对说定了是什么关系，
  只由 `confess`、`partner_up`、`propose` 和 `break_up` 挪动（见 [affinity-model.zh.md](affinity-model.zh.md#关系状态)）。BYOC 关系永远是 `none`。
- `cold_war` —— 是否在冷战（见[冷战](life-events-needs.zh.md#冷战)）。
- `composed_relation` —— 两个档位合起来的名字的键（`best_buddy`、`more_than_friends`、`arch_enemies`……，bond 档 × chemistry 档每格一个，第 −1 档读作第 1 档），
  两条线都在第 1 档或第 −1 档时为 `null`。`relationship_status` 是 `ex` 时，它改为十二个前任关系之一，从不为 `null`：`severed_ex`、`estranged_ex`、`ill_fated_ex`、`love_hate_ex`、`bitter_ex`、`parted_ex`、`lingering_ex`、`rekindled_ex`、`entangled_ex`、`amicable_ex`、`tender_ex` 或 `mending_ex`，按 bond 档分三段、chemistry 档分四段来取（见[前任关系](affinity-model.zh.md#前任关系)）。它是真实档位那一格：不套用这一对的相容与否，虽然她的提示词对不相容的一对读 chemistry 第 1 列的名字
  （见[组合关系](affinity-model.zh.md#组合关系)）。
- `goodwill` —— 她怎么看用户这个人，−1 到 1，从 0 开始。只读：它只在评过的回合和结算的约会上挪动，在判官之前改变少数几种结果的概率，也是她提议让一起洗的澡更进一步的概率；没有提示词读它（见 [goodwill](affinity-model.zh.md#goodwill)）。要不要展示由客户端决定。
- `fame` —— 在顶层，与 `session_id` 并列，不在 `affinity` 里：用户的动作被接受得怎样，每个用户一份、他所有关系共用，−1 到 1，存下第一个会挪动它的回答之前为 `0`。只读：只在动作的回答存下时挪动，改变判官之前对动作那一掷的概率，部署这样设置时也改变[共享记忆显示](memory-layers.zh.md#召回)的概率；没有提示词读它（见 [fame](affinity-model.zh.md#fame)）。`affinity` 为 `null` 时它也在。

响应序列化前会跑 `apply_time_decay()` + `refresh_endpoints()`，这正是要调这条
路由而不是直读 `engine.companion_affinity` 的理由：`warmth` 与 `patience` 由判官
档位、对位线分数和间隔时长推导而来，存储列只是写入时的缓存。直接 `SELECT` 拿到
的关系，用户离开越久读起来越热。

### `GET /bff/v1/comp/affinities/{user_id}`

一次往返拿到该用户所有伴侣的当前好感度 —— 上面那条路由的列表形态，给一行一个
伴侣的列表视图用。路径参数 `{user_id}` 必须与 JWT 的 user_id 相同，不同返回 403。

| Query 参数 | 默认 | 说明 |
|-----------|------|------|
| `limit` | 50 | 钳到 1..=200，不会因超限报错 |
| `cursor` | — | 不透明游标，原样取自上一页的 `next_cursor`。格式错 ⇒ 400 |

```json
{
  "user_id": "…",
  "items": [
    {
      "session_id": "…",
      "genome_id": "…",
      "instance_id": "…",
      "affinity": { "…": "与上面单 session 的形状完全一致" }
    }
  ],
  "next_cursor": null,
  "fame": 0.04
}
```

- **每一行都做与单 session 路由相同的读时刷新。** 少做这一步的行，不会比它要
  取代的存储列更准。
- `genome_id` 是这段关系对应的伴侣 —— 按伴侣建索引的列表可以直接 join，不用为
  解析 session 再打一次请求。它始终存在，BYOC 关系没有 genome，所以为 `null`。
- `instance_id` 是这段关系对应的角色实例，始终有值。两种关系都用它来建键。
- 排序是 `updated_at DESC, session_id DESC`，所以第一页就是列表实际会显示的那
  几行。游标是这两列上的 keyset；`session_id` 用来打破时间戳并列，正是它保证了
  分页边界落在并列行上时既不漏行也不重复。
- 末页的 `next_cursor` 为 `null` —— 一直翻到它为 null 为止。
- **没有好感度行的 session 直接不出现**，而不是带一个 `affinity: null` 出现。
  这个列表由关系行本身驱动，所以「结果里没有」就等于「还没有关系」—— 也就是单
  session 路由报成 `affinity: null` 的那个状态。
- 单个 session 不会有 403/404：响应里只可能出现调用者自己的行，别人的或不存在
  的 session 就是不出现。
- `fame` 是用户的 [fame](affinity-model.zh.md#fame)，和单 session 路由一样：在顶层，每一页都是同一个值，没有时为 `0`。

## 服務端點

`/svc/v1/*` 下是服务间路由。以共享 secret header 放行而非用户 JWT。这些路由分成四棵子树，各自由自己的 secret 把守，消费方只持有它所调用的路由对应的凭据；某棵子树既没有配置自己的 secret，也没有配置能覆盖它的主密钥时，它**不会挂载**——未配置的子树对其路径的响应与任何未知路径一致，都是 `404`：不会是 `403`，也不会是 `200`。已挂载的子树，secret 缺失或错误是 `403`。secret 会 trim，空白视为未设置，少于 32 字节则拒绝启动。

| Secret | Header | 路由 |
|---|---|---|
| `INSIGHTS_EXPORT_SECRET` | `x-insights-export-secret` | [`memories/changes`](#get-svcv1memorieschanges)、[`insights/deletions`](#get-svcv1insightsdeletions) |
| `VIEWS_EXPORT_SECRET` | `x-views-export-secret` | [`views/changes`](#get-svcv1viewschanges)、[`views/deletions`](#get-svcv1viewsdeletions)、[`bios/changes`](#get-svcv1bioschanges) |
| 以上两者任一 | 各自的 header | [`rows/deletions`](#get-svcv1rowsdeletions) |
| `USER_ERASE_SECRET` | `x-user-erase-secret` | [`POST users/{user_id}/erase`](#post-svcv1usersuser_iderase) |
| `GENOME_WRITE_SECRET` | `x-genome-write-secret` | [`POST genomes`](#post-svcv1genomes)、[`PUT genomes/{id}`](#put-svcv1genomesid) |

`SUPER_SECRET` 可以代替以上任何一个 secret，填在同一个 header 里，并且单独设置它就会挂载全部子树。`ADMIN_SECRET` 同样如此，但不包括用户抹除这棵子树（[部署](deploying.zh.md)）。两者都覆盖观念子树：设置了其中任何一个的部署，不设 `VIEWS_EXPORT_SECRET` 也会提供 `views/changes`、`views/deletions` 和 `bios/changes`。观念有单独的 secret，是因为 `world` 类观念包含政治与宗教立场。

所有的流都用同样的方式 keyset 分页。它们背后是什么，见[洞察](insights.zh.md#导出与删除)。

### `GET /svc/v1/memories/changes`

自某个 keyset 游标以来新写入的[共享记忆](memory-layers.zh.md#共享与私有)，供基于这些记忆构建的下游服务使用。导出的是 `companion_memories` 里没有角色实例、带 `category` 的行。私有记忆（用户告诉某一个角色的处境或健康）不在任何导出里；逐轮原文行、embedding，以及关系扫描的片段、弧线和纪事也不导出。需要 `x-insights-export-secret: <INSIGHTS_EXPORT_SECRET>`（缺失或错误回 403）。

| Query | 默认 | 含义 |
|---|---|---|
| `since` | Unix epoch | RFC 3339；严格晚于 `(since, after_id)` 的行 |
| `after_id` | nil UUID | `since` 内的 tie-break——传 `next.id` |
| `limit` | 500 | 夹在 1..=1000 |

```bash
curl -H "x-insights-export-secret: $INSIGHTS_EXPORT_SECRET" \
  "http://localhost:8080/svc/v1/memories/changes?limit=1"
```

```json
{
  "memories": [
    {
      "id": "3c2a…",
      "user_id": "8d1f…",
      "content": "用户每天早上跑步",
      "category": "fact",
      "metadata": { "domain": "everyday", "confidence": "high" },
      "created_at": "2026-10-13T12:00:00.123456Z"
    }
  ],
  "next": { "created_at": "2026-10-13T12:00:00.123456Z", "id": "3c2a…" }
}
```

`metadata` 是抽取给这条记忆的标签，没有存标签时为 `null`。标签照模型写的保存，但有两处例外：`domain` 存的是引擎自己的名称，`basis`（这条记忆依据的行）不存。已存的行保留存入时的 `domain`。

行按 `(created_at, id)` 排序。页满时才有 `next`；同一次遍历内，把它的两个字段原样传回 `since` 与 `after_id`——保留微秒精度、URL 编码——`next` 为 `null` 即结束。截断时间戳的客户端（JavaScript `Date` 只到毫秒）在 1000 行共享同一个 `now()` 时，会一直重取同一页。

**下一次轮询从哪里开始。** 记住最后一行的 `(created_at, id)`；每次新轮询从它往前几秒开始，`since = last.created_at − 5s`，不传 `after_id`。`created_at` 是插入事务开始的时刻，行要到提交才可见；engine 的插入事务都很短。重叠窗口能补上这样的行：上次轮询时事务还没提交，而它的开始不早于你记住的那一行之前五秒。开得更久的事务可能漏掉，从头遍历这条流可以读到。重复回来的行无害：行写入后不再变，按 `id` 去重即可。

**行会离开。** 用户本人可以删除一行（[`DELETE …/memories/{memory_id}`](#delete-v2compuseruser_idmemoriesmemory_id)），之后它以 `kind: memory` 出现在 [`rows/deletions`](#get-svcv1rowsdeletions)。被迁移 `0105` 移到私有层或删除的行也是。抹除会删掉用户的全部行，出现在 [`insights/deletions`](#get-svcv1insightsdeletions)。随 session 一起消失的行（硬删除级联）两边都不报告。

### `GET /svc/v1/insights/deletions`

自某个 keyset 游标以来，引擎抹除过数据的用户，供记忆的镜像照着丢弃。需要 `x-insights-export-secret`（缺失或错误回 403）。它与 [`views/deletions`](#get-svcv1viewsdeletions) 是同一条流，可用 insights secret 读取，所以该镜像不需要第二份凭据。这条流是用户级的；用户本人逐条删除的行在 [`rows/deletions`](#get-svcv1rowsdeletions)。

| Query | 默认 | 含义 |
|---|---|---|
| `since` | Unix epoch | RFC 3339；严格晚于 `(since, after_user)` 的行 |
| `after_user` | nil UUID | `since` 内的 tie-break——传 `next.user_id` |
| `limit` | 500 | 夹在 1..=1000 |

```json
{
  "erasures": [
    { "user_id": "8d1f…", "erased_at": "2026-10-13T12:00:00.123456Z" }
  ],
  "next": { "erased_at": "2026-10-13T12:00:00.123456Z", "user_id": "8d1f…" }
}
```

行按 `(erased_at, user_id)` 排序；页满时才有 `next`，把它原样传回 `since` 与 `after_user`，直到它为 `null`。**镜像必须丢弃它在这里读到的每个 `user_id` 名下的全部内容**：抹除会删掉该用户的记忆和观念，任何 changes 流都无法报告这件事。对同一用户重复抹除会把 `erased_at` 往前移，所以用户可能在流里再次出现；丢弃一个已经丢弃过的用户是空操作。续接方式与其他流相同：记住最后的 `(erased_at, user_id)`，下一次轮询从它往前几秒开始。

### `GET /svc/v1/views/changes`

自某个 keyset 游标以来有变动的[观念](insights.zh.md)，供镜像「每个用户怎样看待人和事」的下游服务使用。需要 `x-views-export-secret`（缺失或错误回 403）。

| Query | 默认 | 含义 |
|---|---|---|
| `since` | Unix epoch | RFC 3339；严格晚于 `(since, after_id)` 的行 |
| `after_id` | nil UUID | `since` 内的 tie-break——传 `next.id` |
| `limit` | 500 | 夹在 1..=1000 |

```bash
curl -H "x-views-export-secret: $VIEWS_EXPORT_SECRET" \
  "http://localhost:8080/svc/v1/views/changes?limit=1"
```

```json
{
  "views": [
    {
      "id": "7d0f…",
      "user_id": "8d1f…",
      "category": "values",
      "statement": "用户看重说到做到",
      "level": "mid",
      "updated_at": "2026-12-21T21:40:03.518204Z"
    }
  ],
  "next": { "updated_at": "2026-12-21T21:40:03.518204Z", "id": "7d0f…" }
}
```

七个类别和四个档位全部导出，包括 `low` 和 `past`。场景与 `net` 留在引擎内部。部署没有 `[tasks.view_extraction]` 段时，`level` 为 `null`。行按 `(updated_at, id)` 排序，分页与 [`memories/changes`](#get-svcv1memorieschanges) 相同。观念的 `updated_at` 每前移一次，它就再出现一次；只有档位变了时不会前移（见下）。按 `id` 去重，以最后一次为准。

**镜像里的 `level` 可能滞后。** 陈述改动或新增证据时，`updated_at` 前移。证据因删除消息或归档关系而减少时，它不动，所以镜像里的档位停在原来的值，直到这条观念再次被改动。阈值改变、任务段增删时它也不动：这之后要从头重新遍历这条流。

**镜像还要读另外两条流。** 这条流无法报告一行已经不存在。用户被抹除，看 [`views/deletions`](#get-svcv1viewsdeletions)；单条观念被删，看 [`rows/deletions`](#get-svcv1rowsdeletions) 里 `kind: view` 的行。抹除不写行墓碑，所以这两条流谁也代替不了谁（见[洞察 → 导出与删除](insights.zh.md#导出与删除)）。

**下一次轮询从哪里开始。** 记住最后一行的 `(updated_at, id)`；每次新轮询从它往前几秒开始，`since = last.updated_at − 5s`，不传 `after_id`。`updated_at` 是写入事务开始的时刻，行要到提交才可见。重叠窗口能补上这样的行：上次轮询时事务还没提交，而它的开始不早于你记住的那一行之前五秒。开得更久的事务可能漏掉，要等这条观念再次改动，或从头遍历这条流，才能读到。

### `GET /svc/v1/views/deletions`

与 [`insights/deletions`](#get-svcv1insightsdeletions) 是同一条抹除流——相同的 query、相同的响应、相同的含义——用 `x-views-export-secret` 放行，供观念的镜像使用。持有观念的镜像必须丢弃它在这里读到的每个 `user_id`。

### `GET /svc/v1/bios/changes`

自某个 keyset 游标以来写成或清空的[小传](insights.zh.md#小传)：每个用户一小段文字，供需要知道「这是个怎样的人」的下游服务使用。需要 `x-views-export-secret`（缺失或错误回 403），因为小传的材料里有观念。

| Query | 默认 | 含义 |
|---|---|---|
| `since` | Unix epoch | RFC 3339 时间戳；取严格晚于 `(since, after_user)` 的行 |
| `after_user` | nil UUID | `since` 相同时的次序，传 `next.user_id` |
| `limit` | 500 | 限制在 1..=1000 |

```bash
curl -H "x-views-export-secret: $VIEWS_EXPORT_SECRET" \
  "http://localhost:8080/svc/v1/bios/changes?limit=1"
```

```json
{
  "bios": [
    { "user_id": "8d1f…", "bio": "这位用户喜欢安静……", "changed_at": "2026-12-27T21:40:03.518204Z" }
  ],
  "next": { "changed_at": "2026-12-27T21:40:03.518204Z", "user_id": "8d1f…" }
}
```

- **`bio: null` 表示小传已清空**，把手里的副本删掉。用户删掉一条共享记忆或一条观念时会清空，剩下的材料不够写时也会清空。
- **每个用户只有一行**，小传每变一次，这一行就移到最后。每个 `user_id` 以最后读到的为准；两次轮询之间清空又重写的，只会看到新的那段。
- **被抹除的用户在这里没有行。** [`views/deletions`](#get-svcv1viewsdeletions) 里出现的 `user_id` 都要丢弃。
- **续接轮询**与 [`views/changes`](#get-svcv1viewschanges) 相同：从最后一个 `changed_at` 往前退几秒开始。

### `GET /svc/v1/rows/deletions`

自某个 keyset 游标以来，已经不在的单条记忆和单条观念，只有 id。两个读取 secret 任一都能放行：`x-insights-export-secret` 对上 `INSIGHTS_EXPORT_SECRET`，或 `x-views-export-secret` 对上 `VIEWS_EXPORT_SECRET`（没有任何一个 header 对上它自己的 secret 时回 403）。两棵子树至少有一棵挂载时，它就挂载。

| Query | 默认 | 含义 |
|---|---|---|
| `since` | Unix epoch | RFC 3339 时间戳；返回严格晚于 `(since, after_id)` 的行 |
| `after_id` | nil UUID | `since` 相同时的平局 id——传 `next.id` |
| `limit` | 500 | 夹在 1..=1000 |

```bash
curl -H "x-views-export-secret: $VIEWS_EXPORT_SECRET" \
  "http://localhost:8080/svc/v1/rows/deletions?limit=1"
```

```json
{
  "deletions": [
    { "kind": "view", "id": "7d0f…", "deleted_at": "2026-12-22T12:00:00.123456Z" }
  ],
  "next": { "deleted_at": "2026-12-22T12:00:00.123456Z", "id": "7d0f…" }
}
```

| `kind` | 这一行为什么不在了 |
|---|---|
| `memory` | 用户本人删除了它，或迁移 `0105` 把它移到了私有层或删除了它。用户删除私有记忆也在这里，那个 id 通常没有哪个导出带过；如果是 `0105` 移过的行，迁移写的那一条保留，不再写第二条。 |
| `view` | 用户本人删除了它，或观念抽取淘汰了它、把它并入了另一条 |

两个 secret 读到的是同一条流：镜像跳过自己不保存的 `kind`。[抹除](#post-svcv1usersuser_iderase)和[归档一段关系](#delete-compinstanceinstance_idsessions)都不在这里写东西。`id` 是被删行的 id。行按 `(deleted_at, id)` 排序，分页与其他流相同。

**对自己保存的 `kind`，镜像删掉该 id 的行，并把每个 `id` 都记为已删除，手里没有这一行也要记。** 删除前一刻取到的 changes 页可能晚于墓碑到达；记得墓碑 id 的镜像就不会把这行再插回去。被删的 id 不会再出现：再次抽取出同一句话，是一条新 id 的新行。

**下一次轮询从哪里开始。** 记住最后一行的 `(deleted_at, id)`；每次新轮询从它往前几秒开始，`since = last.deleted_at − 5s`，不传 `after_id`。`deleted_at` 是删除事务开始的时刻，行要到提交才可见。重叠窗口能补上这样的行：上次轮询时事务还没提交，而它的开始不早于你记住的那一行之前五秒。开得更久的事务可能漏掉，从头遍历这条流可以读到。重复回来的行无害：再删一次已删的行什么都不会发生。

### `POST /svc/v1/users/{user_id}/erase`

抹除引擎关于某个用户派生出的一切，并把该用户列入删除流。供部署在用户删除账号时调用。需要 `x-user-erase-secret: <USER_ERASE_SECRET>`（缺失或错误回 403；`user_id` 不是 UUID 回 400）。这棵子树挂在自己的 secret 之下，所以即使部署没有启用任何导出，抹除也能用。

```bash
curl -X POST -H "x-user-erase-secret: $USER_ERASE_SECRET" \
  "http://localhost:8080/svc/v1/users/8d1f…/erase"
```

```json
{
  "user_id": "8d1f…",
  "erased_at": "2026-10-13T12:00:00.123456Z",
  "deleted": {
    "chat_scene_state": 2, "companion_memories": 63,
    "persona_friths": 0, "persona_philia_events": 0, "persona_philias": 0,
    "persona_story_events": 0, "persona_story_insights": 0, "persona_story_memories": 0,
    "relationship_arcs": 2, "relationship_episodes": 12, "relationship_journal": 9,
    "relationship_scan_state": 2, "user_metadata": 1, "user_views": 37,
    "world_enrollments": 0, "world_memories": 0, "world_posts": 0,
    "world_states": 0
  },
  "blanked": {
    "chat_images_events": 18, "chat_scene_events": 0, "chat_sessions": 3,
    "chat_video_events": 0, "chat_vision_events": 0, "companion_affinity": 2,
    "companion_affinity_events": 240, "companion_decision_events": 412
  }
}
```

`deleted` 统计被移除的行，`blanked` 统计内容被清空但保留的行（id 与时间戳保留），都按表名列出。每张覆盖到的表都会列出，没有可做的就是 `0`；`blanked` 只统计仍然带有内容的行。每一项具体清除什么，见[洞察 → 抹除](insights.zh.md#抹除)。聊天 session 与消息归调用方：session 只会失去冻结在它上面的语音 bootstrap，计在 `blanked.chat_sessions` 里；消息不会被触碰。[抹除留下什么](insights.zh.md#抹除留下什么)列出了它不碰的表，以及各自何时消失。

- **幂等。** 重复调用报告它还找到的行，什么都不剩时各处报 `0`，并把 `erased_at` 往前移。
- **请在删除该用户的 session 或角色实例之前调用。** 她存下的地方和穿着、角色之间的关系，以及关系扫描的表只以实例为键，只有实例行还在时才够得着它们。
- **永久，而且守得住。** 从第一次调用起，引擎不再为该用户写观念、记忆、关系扫描和 fame，也不存地方、穿着和语音 bootstrap，两个回填也都跳过调用方保留下来的聊天历史。该用户之后发来的消息照常回复，语音回合用当场在内存里拼出的 bootstrap，不落库；那一轮的审计行带有内容，再调用一次抹除即可清空。那一轮写在自己消息行上的内容属于聊天历史，例如配置了 `[tasks.chat_vision]` 时对用户所发图片的描述：抹除不碰 `chat_messages`，由你删除那条消息或那个 session 时才消失。抹除那一刻正在进行中的写入仍可能落库，再调用一次即可删掉。没有任何路由能撤销抹除（[洞察 → 抹除](insights.zh.md#抹除)）。

### `POST /svc/v1/genomes`

用一张 [eros-character](eros-character/eros-character-v2.0.md) 卡片创建一个角色 genome，供自己编写角色的下游服务器使用，这样它不必直接写 `engine.persona_genomes`。需要 `x-genome-write-secret: <GENOME_WRITE_SECRET>`（缺失或错误回 403）。请求里没有用户，engine 不做归属检查：归属由调用方自己负责。

```bash
curl -X POST -H "x-genome-write-secret: $GENOME_WRITE_SECRET" -H "Content-Type: application/json" \
  -d '{
        "id": "5b7e0c1a-3d2f-4a6b-9c8d-1e2f3a4b5c6d",
        "card": {
          "spec": "eros-character",
          "spec_version": "2.0",
          "data": { "name": "Aria", "system_prompt": "You are Aria …", "tip_personality": null, "art_metadata": {} }
        }
      }' \
  "http://localhost:8080/svc/v1/genomes"
```

`id` 可选。不带时由 engine 生成；带上时用这个 id 创建。`card` 是整份文档，由打开 BYOC 卡片的同一个函数校验：`spec` 为 `"eros-character"`，`spec_version` 为 `"1"`、`"1.1"`、`"1.2"`、`"1.3"`、`"1.4"`、`"1.5"`、`"1.6"`、`"1.6.1"`、`"1.6.2"`、`"1.7"`、`"1.7.1"`、`"1.7.2"`、`"1.7.3"`、`"1.7.4"`、`"1.7.5"`、`"1.7.6"` 或 `"2.0"`，`data` 里只有 `name`、`system_prompt`、`tip_personality`、`art_metadata`、`phases`。卡片的 [phases](eros-character/eros-character-v2.0.md#phases) 在这里校验，被校验器拒绝时回 `400`，消息指明出错的位置。序列化后至多 64 KiB。请求体里的其他字段一律回 `400`。

| 状态码 | 响应体 | 何时 |
|---|---|---|
| `201` | `{"id": "…"}` | genome 已创建 |
| `200` | `{"id": "…"}` | 带上的 `id` 已经有 genome。什么都不写，存着的 genome 保持原样，即使这次的卡片不同 |
| `400` | `bad_request` | 请求体无法解析、`card` 超限或被校验器拒绝，或卡片文本里含 NUL 字符。消息是固定的，只说明违反了哪条规则，卡片文本从不回显 |
| `403` | `forbidden` | header 缺失或错误 |

**重试创建是安全的**，前提是调用方自己带 `id`：第二次调用回 `200` 和同一个 id，表里仍只有一行。

### `PUT /svc/v1/genomes/{id}`

用一张卡片覆盖一个角色 genome。需要 `x-genome-write-secret: <GENOME_WRITE_SECRET>`。请求体是 `{"card": {…}}`，卡片同上。`name`、`system_prompt`、`tip_personality`、`art_metadata`、`phases` 原地替换，所以卡片不带 `phases` 时，genome 原有的会被清掉；id 和 `created_at` 不变。

```bash
curl -X PUT -H "x-genome-write-secret: $GENOME_WRITE_SECRET" -H "Content-Type: application/json" \
  -d '{ "card": { "spec": "eros-character", "spec_version": "2.0", "data": { "name": "Aria", "system_prompt": "You are Aria …" } } }' \
  "http://localhost:8080/svc/v1/genomes/5b7e0c1a-3d2f-4a6b-9c8d-1e2f3a4b5c6d"
```

| 状态码 | 何时 |
|---|---|
| `204` | genome 已被覆盖 |
| `400` | 路径里的 `id` 不是 UUID，或请求体、卡片被拒绝，同创建 |
| `403` | header 缺失或错误；它先于其他一切检查 |
| `404` | 没有 genome 用这个 `id` |

两条路由都不读取、不列出、不删除 genome。

## 錯誤響應

大多数错误是 JSON 形状 `{"error": "<code>", "message": "<人类可读>"}`。
流式路由（`POST /comp/chat/{session_id}/message/stream`、`POST
/comp/voice/{session_id}/turn/stream`、`POST
/persona/{instance_id}/image/compose`）是例外：这三个路由的大多数失败情形
用的是上文"流前错误"段落描述的 `code` / `message` /
`user_message` 形状，没有 `"error"` 字段。`POST
/comp/voice/{session_id}/turn/interrupt` 本身不是流式接口（成功时返回的是
普通 JSON），但复用了语音轮次的前置检查和错误类型，错误响应用的也是这同一套
形状。群路由（`/v2/comp/group*`）的拒绝响应同样用带代码的形状，每一个 BYOC 拒绝（`byoc_forbidden`、`byoc_card_rejected`、`byoc_unsupported`，以及卡片相关的 `invalid_payload`）也是，无论来自哪条路由；调用方密钥的拒绝（`caller_forbidden`）同样如此。World Town 的路由里，`mention_not_in_thread` 以及配图路由自己的 `409`、`422` 和 `429` 也用它。下表覆盖的是普通形状：

| 狀態碼 | code | 何時 |
|--------|------|------|
| 400 | `bad_request` | handler 检查后拒绝的值（游标不对、`prompt_traits` 不对……）。无法解析的请求体或路径得到的是框架的纯文本拒绝 |
| 401 | — | JWT 缺失 / 格式错 / 过期 / 密钥不符。响应体为空：认证层在任何 handler 之前就作答 |
| 403 | `forbidden` | 路徑 user 跟 JWT user 不匹配，或想讀別人的 session；或 `/svc/v1/*` 的某个 secret header（`x-insights-export-secret`、`x-views-export-secret`、`x-user-erase-secret`、`x-genome-write-secret`）缺失或錯誤 |
| 404 | `not_found` | session / 人格 / 消息 id 不存在 |
| 409 | `conflict` | 资源当前的状态不允许这个操作。改图和视频提示词路由在收到群 session 时返回它，`message` 里含 `wrong_channel`。1:1 的流式与异步发送、`/open`、`/events`、`/effects` 和生活选择路由拒绝群 session 时改用带代码的响应体（`code: wrong_channel`），群路由拒绝非群 session 时也一样。[约会](activities.zh.md)的拒绝不论来自哪条路由，同样用带代码的响应体：`activity_in_progress`、`activity_ended`、`activity_settling`、`choice_pending`，以及 `activity_not_found`（`404`） |
| 422 | `unprocessable` | 格式正确、但取值不可接受的请求 |
| 429 | `too_many_requests` | 达到了每用户并发上限 |
| 500 | `internal` | 其餘一切（DB 錯、LLM API 錯等） |
| 501 | `not_implemented` | 部署没有配置的能力 |
| *provider 自己的状态码* | `upstream` | 上游供应商调用失败（persona compose 端点、改图和 World Town 的配图路由在合成器链条全部失败时；`/open`、`/events` 和生活抉择路由在 companion 链条全部失败时）。自 v1.4.0 起**不再固定是 502**：provider 的状态码原样透传（`529`、`503`、`429`……），没有上游状态码的网关层失败则超时映射为 `504`、其余为 `502`。响应体带 `upstream_status` / `provider_code` / `error_type` 或 `gateway_kind`，以及 `retryable`——见 [compose 端点](#post-personainstance_idimagecompose)。请按 `"error": "upstream"` 这个 key 判断，不要按状态码。 |

## 源码

- `crates/eros-engine-server/src/routes/companion.rs`——对话生命周期 handler、会话列表与归档
- `crates/eros-engine-server/src/routes/companion_stream.rs`——流式对话轮（`message/stream`），含动作 + `image_url` 处理
- `crates/eros-engine-server/src/routes/companion_async.rs`——只入队的对话轮（`v2/comp/session/{session_id}/message/async`）
- `crates/eros-engine-server/src/routes/session_open.rs`——角色先开口：生日、节日开场白与调用方指定的场合（`v2/comp/session/{session_id}/open`）
- `crates/eros-engine-server/src/routes/session_events.rs`——角色讲述的生活事件：抽取，以及讲述它的那条主动消息（她不讲的离线类种类没有）（`v2/comp/session/{session_id}/events`）
- `crates/eros-engine-server/src/routes/session_effects.rs`——角色因被接受的 give 而带着的余效、她的需求和情绪、她的睡眠和正在经历的事件（`v2/comp/session/{session_id}/effects`）
- `crates/eros-engine-server/src/routes/life_choices.rs`——用户对她提出的某次生活选择的回答：接受或拒绝（`v2/comp/session/{session_id}/life-choices/{choice_id}`）
- `crates/eros-engine-server/src/routes/activities.rs`——结束并结算一场约会（`v2/comp/session/{session_id}/activities/{activity_id}/end`）；约会期间谁能发送，以及结算本身，在 `crates/eros-engine-server/src/pipeline/activity.rs`
- `crates/eros-engine-server/src/routes/group.rs`——群管理与群发送路由（`v2/comp/group*`）
- `crates/eros-engine-server/src/routes/reaction.rs`——消息 reaction：设置、撤销与允许列表（`v2/comp/session/{session_id}/message/{message_id}/reaction`、`v2/comp/reactions`）；她自己的 reaction（`chat_reaction` 任务）在 `crates/eros-engine-server/src/pipeline/reaction.rs`
- `crates/eros-engine-server/src/routes/video_compose.rs`——视频提示词任务：启动与读取（`v2/comp/session/{session_id}/message/{message_id}/video/compose`）；任务读什么、怎么走模型链在 `crates/eros-engine-server/src/pipeline/video.rs`
- `crates/eros-engine-server/src/pipeline/chat_queue.rs`——异步对话轮队列 worker
- `crates/eros-engine-server/src/routes/voice.rs`——语音频道轮（`voice/{session_id}/turn/stream`）
- `crates/eros-engine-server/src/routes/persona.rs`——独立图片提示词合成（`/persona/{instance_id}/image/compose`）
- `crates/eros-engine-server/src/routes/byoc.rs`——BYOC 密钥生命周期（`v2/comp/byoc/init`、`v2/comp/byoc/create`）；`crates/eros-engine-server/src/byoc.rs` 负责准入、ticket 和卡片打开
- `crates/eros-engine-server/src/routes/relations.rs`——同一用户的两个角色是什么关系（`v2/comp/instance/{instance_id}/relations*`）
- `crates/eros-engine-server/src/routes/world_roster.rs`——用户的世界里有谁（`/world/{user_id}/roster`）
- `crates/eros-engine-server/src/routes/world_reads.rs`——她的人生故事和每一对的见面（`/world/{user_id}/stories`、`/world/{user_id}/meetings`）
- `crates/eros-engine-server/src/routes/world_town.rs`——World Town 信息流、评论串、评论与配图提示词（`/world/town/*`）
- `crates/eros-engine-server/src/routes/paging.rs`——世界路由的 `limit` 与 `cursor`
- `crates/eros-engine-server/src/routes/bff/companion.rs`——BFF `/bff/v1/comp/chat/*`
- `crates/eros-engine-server/src/routes/bff/affinity.rs`——BFF `/bff/v1/comp/affinity/*`
- `crates/eros-engine-server/src/routes/svc.rs`——服務間導出（`/svc/v1/*`）
- `crates/eros-engine-server/src/routes/genomes.rs`——genome 创建与更新（`/svc/v1/genomes`）
- `crates/eros-engine-server/src/routes/user_rows.rs`——用户本人的记忆与观念列表和删除
- `crates/eros-engine-server/src/routes/health.rs`——`/healthz`
- `crates/eros-engine-server/src/openapi.rs`——Scalar UI spec 元数据
