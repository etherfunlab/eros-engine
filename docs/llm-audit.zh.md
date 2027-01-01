# LLM audit 透传

eros-engine 在流式 chat 路由上暴露一个不透明的 OpenRouter 透传层。
三个 caller 提供的字段原样发给
`openrouter.ai/api/v1/chat/completions`，两个 OpenRouter 的 wire 回显
在 SSE `done` 帧里带回来，一个 deployer 声明的 `headers` 表会给每次出站
调用都带上 app-attribution headers。

引擎不解读内容。PII 脱敏、hash、metadata 语义都是 caller 的责任。

## Inbound：请求体的 `audit` 字段

`POST /comp/chat/{session_id}/message/stream` 与
`POST /v2/comp/session/{session_id}/message/async` 在必填的 `content` /
`client_msg_id` 之外，都接受可选的 `audit` 对象；走 async 端点时，
该字段随队列传递，由 worker 重新校验：

```jsonc
{
  "content": "...",
  "client_msg_id": "01J3333333333333333333333A",
  "audit": {
    "user": "u_<hash-of-internal-id>",     // 可选
    "session_id": "conv_xyz",               // 可选，与 URL 上的 session UUID 不同
    "metadata": {                           // 可选
      "feature": "chat",
      "plan": "pro"
    }
  }
}
```

引擎在转发前强制的上限：

| 字段                    | 上限                                                  |
|-------------------------|-------------------------------------------------------|
| `audit.user`            | `chars ≤ 256`                                         |
| `audit.session_id`      | `chars ≤ 256`                                         |
| `audit.metadata` key 数 | `≤ 16`                                                |
| `audit.metadata` key    | 正则 `^[A-Za-z0-9_.-]{1,64}$`                         |
| `audit.metadata` value  | JSON string，`chars ≤ 512`                            |

违反作为 pre-stream 错误返回 `400 BadRequest`，且不会写任何 user
message 行。

群发送路由 `POST /v2/comp/group/{group_id}/message/stream` 接受同一个对象，上限相同
（违反时返回 `400 invalid_payload`）。在群聊轮次里，它随每位发言者的 `chat_companion` 调用发出。

**隐私：**不要把原始 email / 钱包地址 / 真实姓名放进 `user` ——
要送 hash。OpenRouter 默认保留 request metadata（token 数、延迟），
但不保留 prompt / response 内容。

## Outbound：SSE `done` 帧里的 `usage` 回显

流式端点的 `done` 帧带两个可选字段：

| 字段            | 类型      | 含义                                                                                       |
|-----------------|-----------|--------------------------------------------------------------------------------------------|
| `usage`         | `object?` | 解析后的 OpenRouter `usage` 块：`prompt_tokens`、`completion_tokens`、`total_tokens`；provider 给了的话，再加 `cost`、`prompt_tokens_details` 和 `completion_tokens_details`。 |
| `generation_id` | `string?` | OpenRouter `response.id`。之后可以用它查 `/api/v1/generation` 拿完整 metadata。          |

这两个字段出现在 `done` 帧（`final` 之前的 per-turn 终止帧）。回答的那一跳的模型在更早的 `meta` 帧里，字段是 `model`（[接口参考](api-reference.zh.md#post-compchatsession_idmessagestream)）：它由配置的 id 得出；provider 的响应里点名的模型记在 [`served_model`](#model-和-served_model) 里。后台路径
（dreaming / post_process）**不**把它们返回给 client。

### 从响应里剔除字段

Deployer 可以在服务器上设
`OPENROUTER_USAGE_HIDDEN_KEYS`（逗号分隔）来把 `usage` 回显里指定的顶层
key 剔除掉。典型用途：把批发的 `cost` / `cost_details` 对下游客户隐藏，
同时不影响运维侧可见性。

```bash
OPENROUTER_USAGE_HIDDEN_KEYS=cost,cost_details
```

行为：

- 对 SSE 流式 `done` 帧生效，覆盖 `/comp/chat/{id}/message/stream`
  和 `/comp/voice/{session_id}/turn/stream` 两个路由。
- 完整未过滤的 `usage` 仍会落库；只过滤面向 client 的负载。
- **不**影响 `tracing::info!` 输出 —— 运维可见性照旧。
- 后台路径（dreaming / post_process）本来就不把 `usage` 返回给
  client，env 设了也没区别。
- 只剔除顶层 key；要把整个子树抹掉就列父 key（`cost_details` 会把整个
  对象删掉，而不是只删它内部的字段）。
- 未设或空 → 维持现状（完整透传）。

后台路径（`pipeline::dreaming`、`pipeline::post_process`、
`pipeline::world`、`pipeline::story`）从不把这三个字段返回给 client——它们本来
就没有 client 连着。它们真正产出的是：`pipeline::record_generation` 打的、
与其它所有调用点相同的那行 `tracing::info!`，外加——自 migration `0059`
起——`engine.llm_generations` 里的一行记录；见下面的
[LLM 生成记录表](#llm-生成记录表)。

```
openrouter: call completed session=… generation_id=… model=… served_model=…
prompt_tokens=… completion_tokens=… total_tokens=… cost=…
```

- `world_director` —— World Memories 导演清扫（后台）。每个已加入的 owner 每
  `interval_hours` 调一次。`user` = `11111111-1111-1111-1111-111111111112`
  （world 子系统哨兵，与 dreaming 的 `11111111-1111-1111-1111-111111111111`
  不同）。落库时 `task = "world_director"`；不出现在任何 client 帧上。
- `world_post` —— World Town 的贴文（后台）。每个开启小镇的 owner 在每个存好的
  `world_director` 回合之后调一次；第一次超时或解析不了时，换下一个 fallback 模型再调一次。
  同一个哨兵 user；落库时 `task = "world_post"`；不出现在任何 client 帧上。
- `world_comment` —— World Town 每小时评论轮（后台）。每个有新动态的 owner
  批量调一次。`user` = `11111111-1111-1111-1111-111111111112`（world 子系统
  共享哨兵）。落库时 `task = "world_comment"`；不出现在任何 client 帧上。
- `world_reply` —— World Town 回复响应器（后台）。在一条贴文下每位回复的角色调一
  次，一趟最多三次，按 owner 每 UTC 自然日封顶。同一个哨兵 user；落库时
  `task = "world_reply"`；不出现在任何 client 帧上。
- `world_stories_director` —— World Stories 导演（后台），模块
  `pipeline::story`。它有自己的 sweeper，tick 与 `world_director` 的相同；
  每个被认领的 persona instance 按自己的 `interval_hours` 调一次。
  `user` = `11111111-1111-1111-1111-111111111113`（story 子系统哨兵，延续
  dreaming/world 的序列）。落库时 `task = "world_stories_director"`；不出现在
  任何 client 帧上。

## LLM 生成记录表

Migration `0059` 新增 `engine.llm_generations`：每一次**可计费的 LLM
生成**一行——「可计费」指 provider 返回了 `generation_id` 的那次响应，这正是
provider 计费的单位，也是它自己日志暴露的单位：

```sql
CREATE TABLE engine.llm_generations (
    generation_id TEXT PRIMARY KEY,
    session_id    UUID REFERENCES engine.chat_sessions(id) ON DELETE SET NULL,
    task          TEXT NOT NULL,
    model         TEXT,
    usage         JSONB,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    served_model  TEXT,
    first_token_ms INTEGER,
    duration_ms    INTEGER
);
```

Migration `0098` 新增 `served_model`，可空，没有索引，也没有外键：它不指向任何表。
Migration `0104` 新增 `first_token_ms` 和 `duration_ms`（[见下文](#first_token_ms-和-duration_ms)）。

`pipeline::record_generation` 在引擎里的每一个 LLM 调用点写这一行，取代了旧的
`log_openrouter_usage`。它仍然打出上面那行完全相同的 `openrouter: call
completed` tracing——落库是额外加的，不是取代那行日志。

### `model` 和 `served_model`

provider 可以用另一个模型来服务某个模型 id。`served_model` 是响应里的模型，照 provider 点名的写：响应体的 `model` 字段，或流里各帧的 `model` 字段。
`model` 里是各条路径本来写在那里的东西：

| 路径 | `model` | `served_model` |
|---|---|---|
| 流式的聊天回复、流式的主动消息、流式的输出过滤 | 配置里的 chain 条目 | 那一跳的帧里最后点名的模型；一帧都没点名时为 `NULL` |
| 其余每一次调用 | 响应里的模型 | 同一个词 |

- **每个调用点都写它**，BYOK 的一跳也一样。有记录行的生成，不管有没有点名模型，行都照写。
- **后缀。** 来自模型配置里声明的 provider 时，两列都带 `@provider` 后缀。
- **不点名模型的 provider。** 声明的 provider 在非流式调用上不点名模型时，两列都是配置的 id。
- **按跳算。** 流式调用只留它自己的帧里最后点名的模型：第二跳不沿用第一跳的。独立的 compose 流在一帧都没点名时，两列都退回配置的 id。
- **`0098` 之前写入的行**，`served_model` 为 `NULL`。不回填。

要查「是哪个模型回答的」，读 `served_model`：

```sql
SELECT model, served_model, count(*)
FROM engine.llm_generations
WHERE task = 'chat_companion' AND created_at > now() - interval '7 days'
GROUP BY 1, 2
ORDER BY 3 DESC;
```

在流式的聊天回复上，两列不同的行给出的是 provider 对回答这个配置 id 的模型的叫法：可能是另一个模型，也可能是同一个模型带日期或更长的名字。在写这一列的镜像写入的行上，`NULL` 只表示没有哪一帧点名模型。

### `first_token_ms` 和 `duration_ms`

两列都是整数毫秒，从发出这次尝试的请求起算，而且都只属于产出这一行的那次尝试：前面失败的跳不算在内。

| 列 | 含义 | 何时为 `NULL` |
|---|---|---|
| `first_token_ms` | 到第一个带正文的帧为止。推理帧不算。 | 非流式调用；流式调用但一个字的正文都没发出来 |
| `duration_ms` | 到这次尝试结束为止 | |

`0104` 之前写入的行，两列都是 `NULL`。

流式调用的耗时包括引擎把帧交给客户端的时间，所以客户端读得慢，这个数就偏大。`first_token_ms`
不包括这一轮在发请求之前做的事：判官的调用、等服装管家的时间和前面失败的跳，对用户来说都要另外加上。

各模型的回复多久出第一个字：

```sql
SELECT model,
       count(*)                                                      AS calls,
       percentile_cont(0.5)  WITHIN GROUP (ORDER BY first_token_ms) AS first_token_p50_ms,
       percentile_cont(0.95) WITHIN GROUP (ORDER BY first_token_ms) AS first_token_p95_ms,
       percentile_cont(0.5)  WITHIN GROUP (ORDER BY duration_ms)    AS duration_p50_ms
FROM engine.llm_generations
WHERE task = 'chat_companion'
  AND first_token_ms IS NOT NULL
  AND created_at >= now() - interval '7 days'
GROUP BY model ORDER BY calls DESC;
```

**完整的任务词表。** 每一个会发起 chat-completion 调用的 `[tasks.*]` key
现在都会写这张表：`chat_companion`、`chat_voice`、`chat_speech`、
`chat_input_filter`、`chat_output_filter`、`chat_vision`、
`chat_image_prompt_compose`、`chat_image_edit_compose`、`chat_video_prompt_compose`、`pde_decision`、
`pde_wardrobe`、`pde_scene`、`group_director`、`affinity_evaluation`、`affinity_summary`、`activity_judge`、`scene_extraction`、`chat_reaction`、`turn_signal`、
`dreaming_scan`、`arc_rewrite`、`view_extraction`、`world_director`、
`world_stories_director`、`world_post`、`world_post_image`、`world_comment`、`world_reply`。较早的行里可能有引擎并不认识的任务名。

**其中五个在数据库里不留任何别的记录**——`world_director`、
`world_stories_director`、`world_post`、`world_comment`、`world_reply`。`engine.llm_generations`
是它们唯一的记录。`dreaming_scan` 和 `arc_rewrite` 另外还会在
`engine.relationship_scan_events` 里留一行只含计数的记录（[见下文](#关系扫描)），
`view_extraction` 则在 `engine.view_extraction_events` 里留一行（[见下文](#观念抽取)）。

### 怎么读

`usage` 落库是**未过滤**的：非流式调用里，供应商发了什么就存什么，`cost` 在的话也一并存下。
流式任务（对话回复、群聊导演、`pde_decision`）只存解析后的 usage 块：
prompt、completion、total 三项 token 数、cost，以及供应商原样发来的两份 token 明细
`prompt_tokens_details` 和 `completion_tokens_details`。
`OPENROUTER_USAGE_HIDDEN_KEYS` 只在返回给 client 的那份上剔除 key（见上文），
不影响数据库里存的内容。

按任务统计某个时间窗口的花费。**求 `cost` 的和时，必须同时数出有多少行真的
带了这个键：**

```sql
SELECT task,
       count(*)                                                       AS calls,
       count(*) FILTER (WHERE jsonb_typeof(usage->'cost') = 'number') AS priced,
       sum((usage->>'cost')::numeric)
         FILTER (WHERE jsonb_typeof(usage->'cost') = 'number')        AS cost_of_priced
FROM engine.llm_generations
WHERE created_at >= now() - interval '7 days'
  AND coalesce(model, '') NOT LIKE '%@byok'
GROUP BY task ORDER BY cost_of_priced DESC NULLS LAST;
```

`model` 这个过滤排除 BYOK 的跳，那些花费是终端用户付的；`coalesce` 保留 `model` 为 `NULL` 的行。

**两处过滤判的都是值的类型，不是键在不在。** `usage ? 'cost'` 是最顺手的写法，
但它错两次：`"cost": null` 会被算成 priced，却一分钱也不进那个 sum；而一个非数字
的值——`"cost": "unknown"`，或者一个对象——会让 `::numeric` **直接抛错**，整条
查询中断，而不是返回 `NULL`。`usage` 按供应商响应的样子落库（流式任务存解析后的 usage 块），engine 不校验它的
形状，所以只能由查询来判。`jsonb_typeof(usage->'cost') = 'number'` 对 JSON null、
非数字、键不存在、`usage` 整个为 `NULL` 这四种情况一律为假。

**`cost` 是取决于供应商的键，不是保证有的。** OpenRouter 会在 `usage` 里返回它。Venice 直连把金额
放在 `usage` 旁边，写作 `"cost": {"usd": …, "diem": …}`，engine 把两部分加起来存成 `usage.cost`：
套餐内额度算在 `usd` 里，1 DIEM 算 1 美元。两家给的都是这次调用实际扣的金额。v3.4 之前的 engine 为
Venice 写下的行没有金额；两个位置都不发金额的供应商，它的行也没有。

`priced` 是让这个和能读的那一列：它数的是带着**数值型** cost 的行，也正是那个
sum 求和的范围。整条链路都跑在不带价的供应商上的 task，和是 `NULL`，这很诚实、
也一眼看得出。有坑的是**混合**的 task：一个 `[tasks.*]` 的主
模型带价、fallback 不带价，那么它会给出一个看着挺像样的总额，实际只覆盖了一部分
调用。先看 `priced / calls`，再决定信不信 `cost_of_priced`。

engine 不会拿 token 数乘一张价格表去折算缺失的成本。那等于让 engine 成为「这次
调用花了多少钱」的第二个权威来源，而那张表会跟供应商的真实定价漂移，且漂了没有
任何信号。不带价的那些行，权威在供应商自己的后台，`generation_id` 就是 join
过去的那把键——这正是这张表存在的意义。

推理 token 在 `completion_tokens_details` 里，供应商报了的话键名是 `reasoning_tokens`。所以不管是不是流式，
一个任务花了多少 token 在思考上，都能从它的行里读出来：

```sql
SELECT task, model,
       count(*) AS calls,
       sum((usage->'completion_tokens_details'->>'reasoning_tokens')::numeric)
         FILTER (WHERE jsonb_typeof(usage->'completion_tokens_details'->'reasoning_tokens') = 'number')
                AS reasoning_tokens,
       sum((usage->>'completion_tokens')::numeric)
         FILTER (WHERE jsonb_typeof(usage->'completion_tokens') = 'number')
                AS completion_tokens
FROM engine.llm_generations
WHERE created_at >= now() - interval '7 days'
GROUP BY task, model ORDER BY reasoning_tokens DESC NULLS LAST;
```

和为 `NULL` 表示这一组里没有一行报了这个键，不表示模型没有推理。

### 失败语义：fail-open

父行写入失败时，schema 本身能造成的结构性原因只有一个：`session_id` 没能通过
外键校验——`task`、`model`、`served_model`、`usage` 和两列耗时都没有能失败的约束，`generation_id`
撞车则由 `ON CONFLICT DO NOTHING` 吸收掉了。除此之外的失败都是数据库层面的
瞬时错误。不管是哪种，helper 都打一条 `warn!`，返回 `None`，而不是让这一轮
失败；调用方把这个 `None` 存进自己那个子表的 `generation_id` 列，值为
`NULL`，回复照常送达，跟审计写入成功时一模一样。

**客户端看到的是同一种降级。** 每条流式链路 wire 上的 `done` 帧，
`generation_id` 都是从 `record_generation` 的返回值取的，不是直接取自
provider 响应——所以一次降级的父行写入，连同这一轮客户端收到的那个字段一起
被清空，不只是数据库里的那一行。这样帧和数据库对得上（都是 `NULL`），这正是
目的所在，但代价是：一次内部审计写入失败，客户端在 wire 上是看得见的。

**现在只要降级，整条记录就没了，所有任务一视同仁。** 以前丢的只是 join key：
每个子表行的 `model` 和 `usage` 都直接取自 provider 响应，所以照样保得住。
**子表已经没有这两列了**——一次 generation 的模型和花费只有
`engine.llm_generations` 一份，靠 `generation_id` join 过去取。父行写入降级时，
子行存 `NULL`，也就没有东西可 join，剩下的只有上面那行 tracing 和 provider
自己的日志。世界系统的几个任务（`world_director`、`world_stories_director`、
`world_comment`、`world_reply`）本来就没有子表行，一直是这样；现在所有任务都一样。

**响应里没有 `generation_id` 时同理。** `record_generation` 打完日志就短路，
因为这个 id 就是主键——所以一个不回 id 的 provider，会产生一次计过费、却在
任何表里都没有行的调用，它的模型只活在 tracing 输出里。实际中很少见
（OpenRouter 一定会回 id），但 salvaged-garble 兜底和某些直连 provider 会。

### 外键

**子表的 `generation_id` 列——`chat_messages`、`companion_affinity_events`、
`companion_decision_events`、`chat_images_events`、`chat_vision_events`——每一列都引用这张表**，一律 `ON DELETE SET NULL`，
每一列都有索引。迁移 `0060` 加的，同一个文件里还做了历史数据回填。
`chat_scene_events.generation_id`（[见下文](#场景主管与场景秘书)）也以同样的方式引用这张表、
带索引，从迁移 `0092` 建表时就有；`chat_video_events.generation_id`（[见下文](#enginechat_video_events)）
也一样，从迁移 `0095` 起；`view_extraction_events.generation_id`（[见下文](#观念抽取)）同样如此，从迁移 `0106` 起。

外键没法跟写入路径同一个 release 上线：`fly.toml` 在流量切到新机器之前就跑
`migrate`，约束一加，仍在服务真实流量的旧机器写子行时就会撞上它。所以拆成了
两个 release。

这些约束是 **validated** 的，不是 `NOT VALID`——回溯保证成立，指向一次从未被
记录过的 generation 的行不可能存在。

**`chat_messages.f_generation_id` 是例外：它没有外键，以后也不会加。** 这是另一个带 `generation_id` 的列——过滤生成
id，跟上面的 `chat_messages.generation_id` 是两回事——由另一条 `mark_filtered`
`UPDATE` 路径写入，加约束就得给这条路径单独配一条降级分支，而生产环境里这一列
非空值只有一个。这是一个永久性决定（设计 spec §7.2），不是疏漏。

关系扫描的 `generation_id` 列（`relationship_scan_events`、`relationship_episodes`、
`relationship_arcs`）同样没有外键：它们是关联 id，存的是 `record_generation`
返回的值。

### 记的单位是「每一次计过费的响应」，不是「每一轮」

**一条走了好几个 fallback 模型的链路，一轮会写出好几行。** 每一个拿到过
`generation_id` 的候选响应都单独落一行，不管它的内容最终有没有被采用——
每一个都单独计过费，所以每一个都是这张表要记的单位。没有任何子行指向的那些
行是正常的，而且往往是这张表里最有用的：那是别处一点痕迹都没有的花费。

这条在每一条链路上都成立。语音链、product-QA 链和独立 compose 端点的流式
模式各自持有的那份 `generation_id` 任何时刻只装得下一个候选，所以它们在下一个
候选即将覆盖它的位置把被放弃的那个记下来，也在任何会跳过记录的提前返回之前把
最后一个候选记下来。

有一种情形看着像例外，其实不是：product-QA 链路耗尽、改发 `error_handling`
里的兜底话术时，那次 generation 带着真实 usage 在 `llm_generations` 里，而落库
的 `chat_messages` 行的 `generation_id` 是 `NULL`。两边都
是有意的——那次调用计过费，所以要审计；而那行消息的内容来自话术表、不是那次
调用产出的，把它归到那次调用头上会污染对帐。

## App-attribution headers

在模型配置的 `[providers.openrouter]` 下声明一个 `headers` 表（见
`docs/model-config.zh.md` → “通过 `[providers].openrouter` 覆盖内置
端点”），就能给每次出站 OpenRouter 调用加 header：

```toml
[providers.openrouter]
headers = {
  "HTTP-Referer" = "https://eros.example",
  "X-OpenRouter-Title" = "Eros",
  "X-OpenRouter-Categories" = "companion,roleplay",
}
```

| 常用 header                | 用途                                          |
|-----------------------------|-----------------------------------------------|
| `HTTP-Referer`              | OpenRouter 仪表盘上的 app 标识                |
| `X-OpenRouter-Title`        | OpenRouter app analytics 里显示的名字         |
| `X-OpenRouter-Categories`   | 逗号分隔的 marketplace 分类                   |

没有 `[providers.openrouter]` 条目，或者有条目但没写 `headers` → 维持
现状（不发任何 attribution header）。这是 deployment 级别的设置，不是
per-request —— App-Attribution 的目的是 app-level 聚合。Per-user 维度走
`audit.user`。

`X-OpenRouter-Categories` 原样透传；OpenRouter 对无法识别的值静默忽略，
且只有在同时设了 `HTTP-Referer` 时才生效。

header 的 name/value 在启动时就会校验：引擎自有的 name
（`Authorization`、`Content-Type`，不分大小写）或者不合法的 HTTP header
material 会直接拒绝加载，而不是像以前那样在构造时 warn-and-drop。

**迁移提示：**`OPENROUTER_APP_REFERER` / `OPENROUTER_APP_TITLE` /
`OPENROUTER_APP_CATEGORIES` 环境变量已软废弃——仍然设置也会被静默忽略，
不是启动报错，但也不再起任何作用。请把同样的 header 按上面的写法迁到
`[providers.openrouter].headers` 下。

## 引擎不做的事

- **不持久化 `audit` 对象。**没有任何 DB 列保存 caller 传来的 `audit`
  （`user` / `session_id` / `metadata`）或 attribution 头——它们只是 surface
  字段，转发上游之后就丢弃。但 OpenRouter 的 `model` / `usage` /
  `generation_id` 三元组**是**会落库的——`model`、`served_model` 和 `usage` 落在
  `engine.llm_generations`，`generation_id` 落在那次调用产出的那一行：聊天
  补全落在 `chat_messages.generation_id`（好感度评估和约会判官镜像在
  `companion_affinity_events`，每次 `view_extraction` 调用落在
  `view_extraction_events`（[见下文](#观念抽取)），每次 `pde_decision` judge 运行落在
  `companion_decision_events`，每次图片合成器调用落在
  `chat_images_events`（服装管家的落在那一行的 `inputs.wardrobe.generation_id`），写了行的每次
  `pde_scene` 与 `scene_extraction` 调用落在 `chat_scene_events`（[见下文](#场景主管与场景秘书)），每个视频提示词任务落在 `chat_video_events`（[见下文](#enginechat_video_events)），每次 `chat_vision` describe 调用落在
  `chat_vision_events`——详见下面的[图片链路事件表](#图片链路事件表)；
  `chat_messages.metadata.image` 仍保留现有的 `compose_*` 键，只是多加了一个
  指向 `chat_images_events` 的 `compose_event_id` 指针）——参见上面 `usage`
  过滤那节。自
  migration `0059` 起，上面这些调用——加上 `chat_voice`、
  `chat_input_filter`、`chat_output_filter`、`chat_reaction`、`turn_signal`，以及此前一行都不写的后台任务（`world_director`、
  `world_stories_director`、`world_post`、`world_comment`、`world_reply`、`dreaming_scan`、`arc_rewrite`）——现在也都会在 `engine.llm_generations` 里各落一行；见上面的
  [LLM 生成记录表](#llm-生成记录表)。
- **不 hash。**引擎不会变换 `user` —— caller 负责送 hash。
- **不消毒。**`metadata` 的 key / value 只检查 size / shape，不查内容。
- **不解读。**引擎不会按 audit 字段分组、聚合、报警。Caller 自己接。

## 失败的尝试：`llm_attempts` / `gateway_errors`

七张表都带同样两列可空 `JSONB`——其中五张自 **v1.4.0**（store migration `0050`）起，
`chat_scene_events` 从 `0092` 建表时就有，`chat_video_events` 从 `0095` 建表时就有——记录每一次**失败的** LLM 尝试，
包括被 fallback 救回来的那些，它们本来不会留下任何痕迹：

| 表 | 承载的调用点 |
|---|---|
| `engine.chat_messages` | 对话模型链、输出过滤器、输入过滤器 |
| `engine.chat_vision_events` | `chat_vision` describe |
| `engine.chat_images_events` | 图片 prompt 合成器、服装管家 |
| `engine.companion_decision_events` | PDE 判官、群聊导演 |
| `engine.companion_affinity_events` | 好感度评估、约会判官 |
| `engine.chat_scene_events` | 场景主管、场景秘书 |
| `engine.chat_video_events` | 视频提示词合成器 |
| `engine.persona_event_scripts` | 事件编剧 |

八张表形状完全一致，全量错误视图一个 `UNION ALL` 就够。列是新增的、可空的，
不回填、不建索引。**`NULL` 表示「没什么可记的」**——空数组永远不会写入，
所以「没有失败」只有一种表达。设计见
[LLM error audit spec](superpowers/specs/2026-08-18-llm-error-audit-design.md)；
面向消费方的变化见
[migrating/v1-4-0-llm-error-audit.md](migrating/v1-4-0-llm-error-audit.md)。

### 三个归属，按「这个事实是谁说的」划分

不按产出它的代码路径划分。每个事实只有一个归属，三者不重叠。

| 归属 | 装什么 | 边界 |
|---|---|---|
| `llm_attempts` | **上游**说了什么 | 上游开口了：非 2xx 状态，或 `200` 响应体里带 error 信封 |
| `gateway_errors` | 引擎**通往 provider 的那条路**在哪断的 | 上游没说出任何可用的话：超时、连接重置、TLS 失败、响应无法解析 |
| 各表自己的粗粒度标记（`last_failure`、`status`、`fallback_reason`、`filter_attempts[].reason`） | 这一行的**业务裁决** | 调用**成功**并已计费：空回复、byte-BPE 乱码、拒答、长度截断 |

`200 OK` 的流中途带 `{"error": {...}}`，或以 `finish_reason: "error"` 收尾，
都算 `llm_attempts` 条目，`http_status: 200`——上游开口了，只是没在状态行上说。

每个粗粒度词表都新增了同样两个**指针值**——`upstream_error` /
`gateway_error`，它们只说明「有尝试失败了，细节在那一列」。被它们取代的
传输层标签一律退役；完整的新旧对照表在 migration 指南里。

**标记读哪一个，由整次操作决定，不看最后一跳。** 以操作为单位的标记——
两张事件表的 `last_failure`、`companion_decision_events.status`——只要这次操作
产生过**任何**一条 `llm_attempts`，就记 `upstream_error`，否则记 `gateway_error`。
上游优先：粗粒度值存在的意义就是一眼回答「这一轮有没有 provider 出问题」，
而先吃了 `529`、随后才超时的链路，仍然是 provider 出过问题的一轮。逐跳的真相
就在隔壁一列。`filter_attempts[].reason` 是例外，它每条描述的正好是一次尝试——
那个数组本来就一跳一行。

**byte-BPE 乱码不是 `decode` 网关错误**，尽管这个名字很诱人。调用成功了，
也计费了，所以它是内容裁决：归粗粒度标记管（`garbled`，或
`fallback_reason = "garble_repaired"`），两列都不为它写条目。

### `llm_attempts` 元素

```jsonc
{
  "task": "chat_companion",
  "model": "x-ai/grok-4.20",
  "http_status": 529,
  "provider_code": "529",
  "error_type": "overloaded",
  "upstream_provider_code": "anthropic:overloaded_error",
  "retry_after_s": 30,
  "message": "code=529: Overloaded"
}
```

`task` / `model` / `http_status` / `message` 恒存在；其余四个字段没有时直接
省略，不写 null。`model` 保留配置里的完整 slug，含 `@provider` 后缀。

`http_status` 是原始数字，**绝不是 enum**：OpenRouter 用 `529` 报过载，
Venice 用 `429 MODEL_OVERLOADED` 和 `503 MODEL_AT_CAPACITY`，下一家又会不同。
分类按 HTTP 惯例走（4xx 客户端、5xx 上游、408/429/5xx 可重试），
所以没见过的 `570` 也能被合理处理。这里刻意**没有 `retryable` 字段**——
有了状态码，消费方自己套惯例即可；这一列的契约是「上游说了什么」，
引擎不在里头加自己的判断。

`message` 沿用既有的脱敏保证：压成一行、有长度上限，并丢弃
`metadata.flagged_input`——审核拒绝绝不能把用户的 prompt 原样回灌进审计行。

### `gateway_errors` 元素

```jsonc
{
  "task": "chat_companion",
  "model": "x-ai/grok-4.20",
  "kind": "open_timeout",
  "message": "stream open timeout after 20s"
}
```

`task` / `kind` / `message` 恒存在；`model` 在失败发生于选模型之前（配置错误）
以及链级的 `chain_exhausted` 上省略。

| `kind` | 范围 | 含义 |
|---|---|---|
| `open_timeout` | 单次尝试 | 连接 / 排队 / 等响应头超时 |
| `total_timeout` | 单次尝试 | 单次尝试的整段生成超出上限 |
| `idle_timeout` | 单次尝试 | 字节级空闲看门狗在流中途触发 |
| `transport` | 单次尝试 | 连接重置、TLS 失败、SSE 响应体中断 |
| `decode` | 单次尝试 | 响应到了但解析不了 |
| `config` | 单次尝试 | 本地配置错误（空模型 slug、provider 解析不出来） |
| `chain_exhausted` | 整条链 | 所有候选都失败了。不带 `model` |

三种超时刻意分开：曾经把它们合成一个，结果空闲超时在看板上彻底看不见了。
现在这个区分可以直接用 SQL 查，而不是只能翻日志。

`message` 不会带上 provider 的原始载荷。唯一有这个风险的是 `decode`：解析失败的
`data:` 帧是 provider 的原始输出，可能含有回复正文，所以帧本身只留在日志里，
落库的 message 只说明哪里坏了。需要看字节就去翻日志。

### `filter_attempts` 元素

只要 LLM `output_filter` 有任何一次尝试没能通过校验、传输失败或超时，就会写进
`chat_messages.metadata.filter_attempts[]`——不只是 fail-open 才写，所以一条
最终恢复成功的链路也能看出前面某个模型是为什么被跳过的。

```jsonc
{
  "model": "google/gemini-3.1-flash-lite",
  "reason": "content_filter",
  "emitted": true
}
```

`model` 和 `reason` 恒存在；`emitted` 只在为 `true` 时才会出现在 JSON 里。
`reason` 要么是输出校验闸门共用的四个内容判定之一（`content_filter`、
`refusal_pattern`、`too_short`、`empty`），要么是两个指针值之一
（`upstream_error`、`gateway_error`），指明细节分别落在 `llm_attempts` 还是
`gateway_errors`。

`emitted: true` 表示这次尝试在失败之前，已经把至少一段非空 delta 交给了本轮的
帧通道——这个通道是脱钩且无界的，所以这只能说明确实发送过，不能证明客户端
真的收到或渲染了。落到实际体验上，通常就是用户看到过一个改写气泡，随后被
顶替掉了。没有这个键则说明该次尝试在展示任何文本之前就失败了。两次 `reason`
相同的尝试，有没有这个键是实质性的区别。

### `metadata.inline_filter`

某一跳的 system prompt 里带了内联软化指令
（[`output_filter = "inline"`](model-config.zh.md#inline--由回话模型自己软化)）时，
它送出的 assistant 行、或它失败后留下的空行上会写这个 key：对这一跳触发的
trigger 谓词，写法与 `filter_triggers` 相同，trigger 没有谓词时是 `{}`。它背后
没有模型调用，所以没有 generation id；这一行的 `filter_model`、
`pre_filter_content` 和 `filter_triggers` 保持改写式 filter 与 regex 过滤留下的
样子。

### `task` 判别符

`engine.chat_messages` 用同一对列承载三个调用点，靠每个元素的 `task` 区分。
它就是既有的 `[tasks.*]` 配置 key——同一套词表已经作为 `ChatRequest.task`
存在（它限定 `[[providers.<name>.body]]` 规则的作用范围，从不发给供应商），
也已经在为每个 task 解析模型——不是新造的判别符，而且比新造的
更细：它能区分 `chat_companion` 和 `chat_voice`。v3.4 之前的行里还有 `chat_product_qa`。

| `task` | 表 | 行 |
|---|---|---|
| `chat_companion` / `chat_voice` | `chat_messages` | assistant |
| `chat_output_filter` | `chat_messages` | assistant |
| `chat_input_filter` | `chat_messages` | **user** |
| `chat_vision` | `chat_vision_events` | — |
| `chat_image_prompt_compose` / `chat_image_edit_compose` / `world_post_image` | `chat_images_events` | — |
| `chat_video_prompt_compose` | `chat_video_events` | 任务那一行 |
| `pde_decision` | `companion_decision_events` | — |
| `pde_wardrobe` | `chat_images_events` | 问它的那张图的那一行 |
| `pde_scene` | `chat_scene_events` | 这一轮的 `director` 行 |
| `group_director` | `companion_decision_events` | — |
| `affinity_evaluation` | `companion_affinity_events` | — |
| `activity_judge` | `companion_affinity_events` | 约会的 `activity` 行 |
| `scene_extraction` | `chat_scene_events` | 这一轮的 `secretary` 行 |
| `event_script` | `persona_event_scripts` | 这个事件的那一行 |
| `chat_reaction` | — | 无：失败的一跳只打日志，有 generation 的照样进 `llm_generations` |
| `turn_signal` | — | 无：失败的一跳只打日志，有 generation 的照样进 `llm_generations` |
| `chat_speech` | — | 无：失败的一跳只打日志，有 generation 的照样进 `llm_generations` |
| `view_extraction` | — | 无：这次运行在 `view_extraction_events` 里的行只有 `status`，没有失败列；失败的一跳只打日志 |

输入过滤器是 v1.4.0 之前**完全没有任何失败记录**的那个调用点。它的失败落在
`role='user'` 行上，与该行早就在记录的成功审计
（`pre_filter_content` / `filter_model` / `filter_triggers` / `f_generation_id`）
并排——所以要查它，去查 user 行，不是 assistant 行。

### 两个计数陷阱

**`chain_exhausted` 不等于这一轮什么都没送出去。** 伪 ghost 轮次会写它，
乱码修复轮次也会写。后者里每个候选确实都失败了——这条记录没错——
只是这一轮随后从一个乱码 hop 里抢救出了文本。要区分，请同时读
`chat_messages.metadata.fallback_reason`：`stream_failure` 是罐头短语，
`garble_repaired` 是抢救出来的文本。

**一轮只贡献一份列表。** 累积的失败只写在**收尾**那一行上——正常回复、ghost、
伪 ghost 或乱码修复行。被取代的截断气泡两列都是 `NULL`，即便它自己那次尝试
就在收尾行的列表里。不要跨一轮的多行做求和。

### 协议上的同一份形状

`ProtocolFrame::Final` 用同样的 Rust 类型序列化出同样的结构——只有一个
序列化器，不是两个。`final` 帧上的 `llm_attempts` / `gateway_errors`
**不是致命错误**，见
[api-reference.zh.md](api-reference.zh.md#post-compchatsession_idmessagestream)。
好感度评估与 `chat_vision` 的失败只写进各自的表，按设计永不上协议；场景秘书在这一轮结束之后才跑，它的失败也一样。
场景主管的失败会进汇合了它的那一轮的 `final` 帧，排在判官的之后。

## 观念抽取

[观念抽取](insights.zh.md#抽取)（任务 `view_extraction`）每调用一次，`engine.view_extraction_events`
里就有一行，不管是平时的运行还是回填的一批。没有可读的行时不发调用，也不留行。

- **只有计数。** 这一行记着读了多少行、按 `op` 计数的通过的操作（`applied`）、按原因计数的被丢弃的操作
  （`rejected`），以及淘汰的观念数。里面没有用户打的字，没有陈述，也没有模型的回复原文：无法使用的回复，原文不保存在任何地方。
- **没有用户列。** 要查到是哪个用户，靠它的首尾消息（`first_message_id`、`last_message_id`），或者它的生成记录在
  `llm_generations` 里的会话。抹除不动这张表。
- **`status`** 取值 `ok`（至少一个操作通过）、`empty`（一个都没通过）、`parse_error`（没有可用的 `ops`，
  或回复因长度被截断）、`failed`（调用或写入失败）。同一个用户连续第三次 `parse_error` 或 `failed` 时，这一批行会被跳过。

```sql
SELECT status, count(*) AS runs, sum(lines) AS lines, sum(evicted) AS evicted
FROM engine.view_extraction_events
WHERE created_at >= now() - interval '7 days'
GROUP BY status ORDER BY runs DESC;
```

某一种原因的 `rejected` 特别多，说明 prompt 或这个段的某个上限需要调整。各列、各种原因和按用户查的语句见
[insights.zh.md](insights.zh.md#审计)。

## 关系扫描

`engine.relationship_scan_events` 是关系扫描（[记忆层 → 关系记忆](memory-layers.zh.md#关系记忆)）的读数：每次真正调用了模型的扫描或弧线改写记一行，只有计数和 id。不需要调用的扫描（这一截里没有可读的内容）不留行。

| 列 | 含义 |
|----|------|
| `instance_id` | 这段关系。`ON DELETE SET NULL`：行比实例活得久。 |
| `kind` | `scan`（实时扫描）、`arc`（弧线改写）或 `backfill`（`backfill-dreaming` 的一段）。 |
| `status` | 见下表。 |
| `model` | 实际服务这次调用的那一跳（配置链里的条目）；没有拿到响应时为 `NULL`。 |
| `served_fallback` | 由 fallback 而非主模型服务时为 `true`。 |
| `rows_covered` | 这次扫描读到的聊天行数（`arc` 行为 0）。 |
| `memories_written`、`episode_written`、`journal_written` | 这次扫描写了什么：记忆条数（共享层与私有层合计）、是否写了片段、纪事行数。 |
| `reject` | 引擎为什么拒绝了弧线改写的第一份回复：`too_long`、`shrunk`、`opening_missing` 或 `opening_too_long`。没有拒绝过时为 `NULL`，`scan` 和 `backfill` 行也是。 |
| `generation_id` | 关联到 `engine.llm_generations`（task 为 `dreaming_scan` 或 `arc_rewrite`）的 id；没有外键。`arc` 行上是最后一次调用的 id，那次调用没有拿到回复时为 `NULL`。 |
| `created_at` | 这次尝试结束的时间。 |

| `status` | `scan` / `backfill` | `arc` |
|----------|---------------------|-------|
| `ok` | 写入了东西。 | 新弧线已存下，片段已折入。 |
| `empty` | 调用成功但什么都没写；或扫描途中关系被归档或抹除，这次扫描的写入被丢弃。 | 调用期间关系被归档或抹除。 |
| `parse_error` | 回复里没有 JSON 对象。 | 回复里没有带非空 `arc` 的对象。 |
| `rejected` | — | 引擎拒绝了拿到的最后一份回复：通常是第二份；如果对这段关系的认领已经失效或无法确认，就不再要第二份，这时是第一份。 |
| `failed` | 调用失败，或调用之后的 embedding 调用、主人读取、片段写入、认领检查、游标写入失败。 | 调用失败，或弧线写入失败。 |

`failed` 或 `parse_error` 的实时扫描游标不动，隔一个闲置周期重试；连续第三次跳过这一截。不是 `ok` 也不是 `empty` 的 `arc` 行计入这段关系的三振上限。

**一次弧线改写可能调用两次。** 被引擎拒绝的回复，会在同一次运行里再要一次（见 [memory-layers.zh.md](memory-layers.zh.md#关系弧线)）。即使第二份通过，`reject` 仍保留第一次的拒绝原因，所以带 `reject` 的 `ok` 行就是靠重试救回来的改写。每次拿到回复的调用在 `llm_generations` 里各有一行，`generation_id` 属于最后一次，第一次只能按任务和时间去找。第二次调用失败时，这一行是 `failed`，带 `reject`，没有 `generation_id`。

```sql
SELECT status, reject, count(*) AS runs
FROM engine.relationship_scan_events
WHERE kind = 'arc' AND created_at >= now() - interval '30 days'
GROUP BY status, reject ORDER BY runs DESC;
```

**fallback 的沉默。** 在一个生产部署上实测，有一个候选模型完全不产出纪事，所以要盯着 fallback 服务的扫描写出了多少纪事。由 fallback 服务的扫描不论状态如何，都会打一条带纪事条数的 warn 日志。

```sql
SELECT model, served_fallback,
       count(*)             AS scans,
       sum(journal_written) AS journal_rows,
       sum(memories_written) AS memories
FROM engine.relationship_scan_events
WHERE kind IN ('scan', 'backfill') AND status IN ('ok', 'empty')
  AND created_at >= now() - interval '7 days'
GROUP BY model, served_fallback
ORDER BY scans DESC;
```

在 `[tasks.dreaming_scan]` 上设 `fallback = []` 能让纪事始终由主模型产出，代价是主模型故障期间扫描会失败。

这张表不存文本，所以归档关系和抹除用户都不动它。它的写入是 fail-open 的：丢一行只打 warn，绝不会撤销它所描述的那次扫描。

## 图片链路事件表

两张 append-only 表分别记录每一次图片合成器调用和 `chat_vision` describe
调用。两张表都是**尽力而为的遥测，不是有保证的账本**：INSERT 会被 await，
但有一个较短的 `AUDIT_WRITE_TIMEOUT` 兜底，出错或超时都会 `warn!` 一条日志
然后丢弃——一次审计写入失败或卡住只是丢掉这一行事件，绝不影响这一轮对话
（与 `companion_decision_events` 同样的纪律）。自迁移 0058 起，这两张表
——连同 `companion_decision_events`——的
`instance_id` / `session_id` / `message_id` 都带上了真正的外键，一律
`ON DELETE SET NULL`，且一律 `NOT VALID` —— 约束对此后写入的每一行生效，
迁移前就已经指向被删父行的少数几个 id 原样留着。一行仍然可以比它指向的东西
活得更久，但不能再先于它存在。
`user_id` 刻意不加：给「这行归谁」那一列加外键，不是删掉证据，就是把唯一能
查到它的把手置空。

与 `chat_messages`（从 `chat_sessions` 级联删除）不同，删除一个 session
并不会连带删掉这两张表里的行——只会把 `session_id` 指针置空，行本身留下，
因为审计表的意义正在于线索比它指向的东西活得久。两张表都保存着原文用户文本
（`chat_images_events.inputs.latest_user_msg` / `.recent_scene`；
`chat_vision_events.image_url`，往往是带签名、带 token 的 URL）。
删除账号同样不会波及这两张表：抹除路由（`POST /svc/v1/users/{user_id}/erase`，
挂在 `USER_ERASE_SECRET` 或 `SUPER_SECRET` 之下）会清空这些文本、保留行（[Insights → 抹除](insights.zh.md#抹除)），
所以 deployer 的擦除流程要调用它。
两张表也都没有配套的清理策略：
只要部署一直跑着，行数就会无限增长，如果这对你的部署有影响，请自行规划
分区方案或清理 cron。

### `engine.chat_images_events`

每次图片合成器 LLM 调用一行，来自**任意** caller——聊天轮次里委托的图片
prompt、独立端点 `POST /persona/{instance_id}/image/compose` 的任一种
流式模式、
`POST /v2/comp/session/{session_id}/message/{message_id}/image/edit`，或者
`POST /world/town/{user_id}/posts/{post_id}/image-request`。

| 列 | 类型 | 含义 |
|---|---|---|
| `id` | `UUID` | 行 id——见下面的关联关系。 |
| `source` | `TEXT` | `chat_reply_text_image` \| `chat_reply_image` \| `compose_endpoint` \| `compose_endpoint_stream` \| `image_edit`（见下文）\| `event`（生活事件的图，`POST …/events`；以及 `bathe_together`、`body_wash_together` 或 `hot_tub_together` 被接受时她的图，`POST …/life-choices/{choice_id}`）\| `world_post`（见下文）。 |
| `user_id` | `UUID` | |
| `instance_id` | `UUID?` | 角色实例；caller 没有实例上下文时为 NULL。 |
| `session_id` | `UUID?` | 聊天 session；独立端点和 `world_post` 行没有 session，恒为 NULL。 |
| `status` | `TEXT` | `ok` \| `exhausted` \| `not_configured`。 |
| `inputs` | `JSONB` | 合成器的槽位，结构化保存：`{appearance, clothing, body_state, current_state, place, last_place, partner_gender, intimacy, recent_scene, latest_user_msg, style, aspect_ratio}`，聊天流水线画的每一张图再加 `day_part`，即 `[此刻时段]` 那一段写的内容（`清晨`、`白天`、`傍晚`、`晚上` 或 `深夜`；独立端点、改图端点和 v3.4 之前写下的行没有这个键）。`current_state` 是 `[此刻状态]` 那一段写的内容（她当时在做什么的标签，[见合成器](model-config.zh.md#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)），这一段不存在时为 `""`，独立端点上永远如此。`place` 是 `[此刻所在]` 那一段写的内容，即[场景主管](model-config.zh.md#taskspde_scene--场景主管opt-in)给这一轮定的场景，这一段不存在时为 `""`，关闭场景主管时、独立端点、群聊回合和事件消息上永远如此。`last_place` 是 `[刚才所在]` 那一段写的内容，即这一轮没有场景主管给的场景时从之前带过来的地方，这一段不存在时为 `""`，关闭场景主管时、独立端点和群聊回合上永远如此。开始一件一起做的事而没拿到场景主管的 `after` 的那一轮，两者都是 `""`。`partner_gender` 是 `[对方]` 那一段写的内容（`男性` 或 `女性`），这一段不存在时为 `""`，独立端点上永远如此。`intimacy` 是发出去的 `[亲密]` 那一段，连标题行在内（1:1 聊天的图里激情组谁主动、对方穿着什么），这一段不存在时为 `""`，独立端点、群聊回合和事件消息上永远如此。`clothing` 是 `[此刻穿着]` 写的内容：开始天然组种类、一起游泳、水肺潜水、冲浪、玩帆板、晒日光浴、泡温泉或蒸桑拿的那一轮，以及一起上床进行期间，是引擎自己写的（`什么都没穿`，怕冷的角色在陆地上光着身子时是 `身上只披着一件外套，里面什么都没穿`（见[那件外套](life-events-needs.zh.md#那件外套)）、泳装阶梯上的那一件、浴巾、桑拿阶梯上的那一句、激情组里她那一方的穿着，或她穿进水里的那一身，[见合成器](model-config.zh.md#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)）；被接受的 `ask_wear` 的图上是这次请求给她穿上的；被接受的 `ask_wear_accessory` 的图上是底子加上配饰的说法，`女仆装，戴着项链`（见[请她戴上配饰](life-events-needs.zh.md#请她戴上配饰)）；`setting` 为 `unclothed` 的角色，每张图上都是 `什么都没穿`（见[没有衣服的世界](life-events-needs.zh.md#没有衣服的世界)）。`battle_maidens` 里开始并肩作战或切磋的那一轮，`[此刻穿着]` 显示的是撕破的那一行，`clothing` 记的是没撕破的（见[美斗士的世界](life-events-needs.zh.md#美斗士的世界)）。开始一件有天然组对应动作、用户的 `fkk` 让她解开一半的事的那一轮，`[此刻穿着]` 显示的是解开一半的底衣，`clothing` 记的是底衣本身，`current_state` 记的是不带后缀的标签，所以这一行自己看不出她当时解开了一半：要从事件指向的那条用户消息的动作上的 `fkk` 读。她存下的穿着记的是这两种显示出来的那一行，所以那一轮之后的图，`clothing` 里可以是撕破的或解开一半的那一行；带 `remain_clothing: true` 的 `sex_together`，那一行本身就是引擎给她写的穿着，动作同时带 `fkk` 时是解开一半的，`clothing` 记的就是图里的那一行（[fkk 的规则](api-reference.zh.md#post-compchatsession_idmessagestream)）。`clothing_source` 写明是谁定的穿着，按画图入口取用的顺序（见[服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)）：`engine`（引擎自己写的穿着：`unclothed` 的 `什么都没穿`，水里、天然组和性，穿进水里的那一身，以及被接受的 `ask_wear` 的泳衣、浴巾、款式的措辞或 `topless` 那一句，还有它为一起做的动作存下的那一行，用在之后没有别的来源定穿着的图上）、`plan`（这一轮自己的穿着：指定的 `outfit`、被接受的 `strip` 或 `ask_strip`、`strip` 事件，关闭服装管家时还有判官或群聊导演的 `clothing`）或 `steward`，被接受的 `ask_wear_accessory` 以她存下的穿着为底子时，是那身穿着自己的来源；开不开服装管家都写，这一格为 `（无）` 时没有这个键。`wear` 是她换上的款式：被接受的 `ask_wear` 的图上是它的线上取值（不带款式时为 `none`），把那一身穿进水里的图上是留着的那个款式，被接受的 `ask_wear_accessory` 以她存下的穿着为底子时是那身穿着的 `wear`；其余的图都没有这个键（见[她先换了衣服](life-events-needs.zh.md#她先换了衣服)）。`accessory` 是被接受的 `ask_wear_accessory` 的线上取值（`mask`、`necklace`、`earrings`、`lipstick`、`shoes`、`socks`、`stockings`、`hat` 或 `tattoo_sticker`），其余的图都没有这个键。`wardrobe` 只在问过服装管家时出现：`{status, generation_id, brief, items, last_worn, now}`；这一轮的回复生成时已经读到服装管家的结论，就再加 `reply`（`true`）（图文同回的 1:1 回合在回复之前问它，最多等 2 秒；等待用完时和其余的图上都没有这个键）；被接受的 `ask_wear` 的图上再加 `asked`，即发出去的 `[对方想让她换上]` 那一段；卡片带 `lucky_color` 时再加 `lucky_color`，即发出去的 `[幸运色]` 那一段；`[穿衣倾向]` 那一段发出了哪几行，就再加 `fear_cold: true`、`fear_heat: true`、`decorum` 和 `underwear`（后两个各为 `"love"` 或 `"dislike"`）中相应的那几个；载荷里有 `[世界规则]` 那一段时再加 `world_rules`，即发出去的那一段（见[世界规则](life-events-needs.zh.md#世界规则)）。`status` 为 `ok`，整条链没给出答案时为 `exhausted`；`generation_id` 是给出答案的那次尝试的，或最后一次有回应的尝试的；没有一次尝试有回应，或回应里没有 generation id 时没有这个键；`brief`（`[穿搭设定]`）、`items`（`[衣柜]`）、`last_worn`（`[上次穿着]`）和 `now`（`[此刻时间]`）是它载荷里这几段发出去的原样，`（无）` 记为 `""`。加上服装管家和合成器读得一样的 `appearance`、`current_state`、`place`、`recent_scene` 和 `latest_user_msg`，这一行就有服装管家的整个请求，卡片或衣柜改过之后也能拿另一份提示词重放这次调用；它的答案就是 `clothing`。群聊里画进第二个人的轮次多一个 `companion`：`{name, appearance, personality}`。空槽位记为 `""`，不是 prompt 渲染时用的 `（无）` 占位符——那个替换是渲染细节，不是输入本身。`latest_user_msg` 按 `source` 不同而不同：`chat_reply_image` 传的是原始的 `user_msg.content`，而 `chat_reply_text_image` 传的是 `effective_user_msg`——input filter 改写之后的版本。两者都如实记录了合成器那一轮实际看到的内容；跨这两个 source 比对行的运维应该预期这个差异，不要当成不一致。群聊的[进群轮次](group-chat.zh.md#进群轮次)里，不论 `source` 是哪个，该槽位都是进群行。带用户动作的轮次里，该槽位是动作标记加上文本，再加一句说明已作出的回应的话。用户发了图的 `chat_reply_text_image` 轮次里，该槽位前面先放回复读到的这张图的前导：`[用户发送了一张图片]` 和它的描述，没能识别时为 `[用户发送了一张图片，但内容无法识别]`。`recent_scene` 里她之前的图不带 caption：1:1 聊天回合的行和 `event` 行写作 `（发送了一张图片）`，群聊回合的行写作 `（发了一张照片）`。v2.10.5 之前写下的 1:1 行和 `event` 行在那里带着 caption，和判官读的对话记录一样。`event` 行的 `latest_user_msg` 为空（这张图没有用户消息要），`recent_scene` 以她的话结尾，写作 `AI: …`。被接受的 `ask_wear` 的图上，`recent_scene` 是 `""`（composer 和服装管家都看不到换衣服之前的那些行），`current_state` 末尾是引擎写的那句 `刚换上对方想看的这一身，正在给对方看`。被接受的 `ask_wear_accessory` 的图上，`recent_scene` 照常保留，`current_state` 末尾是 `刚戴上对方想看的项链，正在给对方看`（口红是 `刚涂上对方想看的口红`），`wardrobe` 没有 `asked`。 |
| `subject` | `TEXT?` | 合成器自己的 `prompt` 字段。`status = "ok"` 之外恒为 NULL。 |
| `caption` | `TEXT?` | 合成器没写 caption 时为 NULL，包括非 JSON 回退的情形——此时整段回复变成 `subject`。 |
| `composed_prompt` | `TEXT?` | 拼装出的线上 wire 字符串——style 预设（用了用户自己写的 [`style_text`](model-config.zh.md#用户自己写的画风) 时没有）+ 角色外观 + subject，也就是下游消费方实际拿到的那个字符串。**每一行只要产出过它就会保存**，包括聊天路径上的 `exhausted` 和 `not_configured`（肖像回退仍会拼出一个 wire prompt，这一列就是唯一记录了当时画的到底是什么的地方）；只有独立端点、`image_edit` 端点和 `world_post` 的 `exhausted` 行是 NULL——三者失败时都没拼装任何东西（后两者同样没有肖像回退）。 |
| `variant` | `TEXT?` | 解析出的 `prompt_variant` key；`"raw"` 是普通 key，不是跳过标记。 |
| `generation_id` | `TEXT?` | join 进 `engine.llm_generations` 的 key——应答的模型和它的 usage 都在那张表里，从这一列 join 过去拿。它也是这一行为自己那次调用留下的全部审计线索。成功时有值；`exhausted` 时只要最后一次尝试确实拿到过应答也有值：聊天路径和非流式端点共用的 `empty`/`empty_prompt`（都走 `run_image_prompt_compose` 那一套共享的链路遍历），以及独立端点流式模式下先流出 metadata、之后才断掉的候选——那份证据会被保留，因为 provider 应答了，可能已经计费。只有在任意路径上完全没有应答回来时才是 NULL：什么都没捕获到就断掉或超时，或者 `not_configured`（压根没发起调用）。**自 v1.4.0 起，「provider 到底有没有应答」这条判据落在这一列上**，`last_failure` 不再兼任它的粗粒度副本，这也正是当初用来编码它的两个标签（`stream_open_failed` / `stream_died_midway`）被取消的原因。有一处要留意：`model` 列删掉之后，一个应答了但不回 `id` 的 provider，读起来跟压根没应答一样——以前 `model` 会退回到那次尝试的模型 id，现在这一列已经不存在了。区分这两种情况要看 `attempts` 和 `last_failure`。 |
| `attempts` | `SMALLINT` | 实际调用了 `[primary, ...fallback]` 里多少个模型；`not_configured` 时为 `0`。 |
| `last_failure` | `TEXT?` | 最后一次尝试为什么失败；`status = "ok"` 或 `"not_configured"`（压根没发起尝试，也就无所谓失败）时为 NULL。取值：`empty` \| `empty_prompt` \| `upstream_error` \| `gateway_error`。自由文本列，不是 CHECK——这个词表会随新失败模式的出现而增长。前两个是**内容裁决**：调用成功了也计费了，只是产出不可用。后两个是**指针值**，指明下面两列中哪一列存着逐 hop 的细节；自 v1.4.0 起它们取代了 `model_error` / `timeout` 以及流式模式的 `stream_open_failed` / `stream_died_midway`——那四个标签里每一个都同时覆盖了 provider 状态和本地超时，所以一并退役，这一列现在无论由哪个端点写入读起来都一样（见[失败的尝试](#失败的尝试llm_attempts--gateway_errors)）。**`empty` 在流式模式下也能出现**，不止链路遍历那两条路径——一个候选压根没开流（没有内容块），但流本身正常结束，也记 `empty`，跟链路遍历里内容层面「空回复」那一支同名，因为两者说的是同一件事：provider 应答了，可能已经计费。 |
| `llm_attempts` | `JSONB?` | provider 应答了但报了失败的每一个 hop。合成器的条目除 `source` 为 `"world_post"` 或 `"image_edit"` 外都是 `task = "chat_image_prompt_compose"`；`world_post` 行是 `"world_post_image"`；`image_edit` 行恒为 `"chat_image_edit_compose"`——即便这次编辑实际走的是合成任务的回退链，见[模型配置 → 图片-EDIT 合成器](model-config.zh.md#taskschat_image_edit_compose--图片-edit-合成器可选)。服装管家的条目是 `task = "pde_wardrobe"`，排在合成器的前面。一个都没有时为 NULL——见[失败的尝试](#失败的尝试llm_attempts--gateway_errors)。 |
| `gateway_errors` | `JSONB?` | 我们通往 provider 的路断掉的每一个 hop，服装管家的在前，同上。一个都没有时为 NULL。 |
| `created_at` | `TIMESTAMPTZ` | |

- `image_edit` —— `POST /v2/comp/session/{session_id}/message/{message_id}/image/edit`。
  它的 `inputs` 是自己的七个键，不同于聊天合成器：`appearance`、`source_message_id`、
  `source_subject`、`source_caption`、`instruction`、`style`、`aspect_ratio`。
  两种形状里的 `style` 都是 `[风格]` 那一段写的内容：预设，或请求带了
  [`style_text`](model-config.zh.md#用户自己写的画风) 时用户自己的话。合成器没给出结果、图改按预设来画时，这里记的仍是用户的话。
  看 `source` 就知道该按哪种形状读。按 `status` 分组查
  `engine.chat_images_events WHERE source = 'image_edit'`，就是「编辑被用得多不多、
  合成器多久拒一次」的读数。
- `world_post` —— [World Town 贴文的配图](world-system.zh.md#贴文配图)，每合成一次提示词一行。`instance_id` 是贴文作者。
  它的 `inputs` 是聊天合成器的那些键，再加 `post`，即贴文的正文。`clothing` 在作者的世界是 `unclothed` 时为 `什么都没穿`，否则为 `""`；
  `style` 和 `aspect_ratio` 是请求里的；除 `appearance` 外其余槽位都是 `""`。没有 `day_part` 和 `clothing_source`。

**服装管家的调用**记在问它的那张图的那一行上，写在 `inputs.wardrobe` 里，它失败的尝试并入这一行的
`llm_attempts` / `gateway_errors`。要看 1:1 回合的回复有多少次读到了给这张图定的穿着，就看
`inputs.wardrobe.reply`：带 `inputs.wardrobe` 的 `chat_reply_text_image` 行里有这个键的占比。此外还去哪里，要看是哪种图：1:1 回合和群聊回合的图上，它们也和合成器的一起
进这一轮的 `final` 帧；事件消息的图上，它们和合成器的一样只在这一行里——那条消息以流式返回时，它的 `final`
帧只带她回复的失败。

**回读这张表。** engine 会回读这张表来驱动请求：取一个角色实例在某个时刻之前 45 分钟以内、`inputs.clothing`
不为空或带有 `inputs.wear` 的最新一行，读其中四样——`inputs.clothing`、`inputs.clothing_source`、`inputs.wear` 和
`created_at`。只为两件事读，开不开服装管家都一样：被接受的 `ask_wear` 的 `topless` 那一句；以及在写入天然组和激情组之外在水里的一起做的
事件、晒日光浴或蒸桑拿的那条用户消息的时刻，决定这个事件让她穿着什么。服装管家的 `[上次穿着]` 和之后各轮 reply prompt 带入的穿着读的是
`engine.chat_scene_state` 里她存下的穿着，图在写这一行的同时按[模型配置 → 服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)里的那张表写它。
独立端点和改图端点的行不带穿着，从不会被读到；`world_post` 行只在作者的世界是 `unclothed` 时才带穿着。

`status` 刻意只有三个值：`exhausted` 表示「这次调用没产出可用的合成结果」，
涵盖包括流式端点中途死掉在内的所有原因，具体区分交给 `last_failure`。

**在当前的门控下，`not_configured` 在这张表上不可达。**
`build_delegated_image_prompt` 只在 `ReplyImage`/`ReplyTextImage` 时跑，而
action-plan 的 guard 只有在配置了 `[tasks.chat_image_prompt_compose]`
时才会产出这两个 action（`model_config` 是启动时定死的 `Arc`，不支持热加载）；
一次没配置该 task 的强制出图请求，会在路由层就 422，根本走不到合成器调用。
非流式端点同样会在缺任务时先 501，不做任何实际工作。这个取值继续留在
CHECK 里——事后收窄 CHECK 要过一次 migration，而这个仓库的一贯原则是保留
能力而不是拔掉它——它是留给未来某个不受此门控约束的调用方的，不是你今天在
线上部署里会实际观察到的状态。对照下面的 `chat_vision_events`：那张表的
`not_configured` 既可达，还是最有价值的一个状态。两张表不要混着理解。

**没有 `message_id` 列。** 合成器在 assistant 行存在*之前*就跑完了——聊天
路径上合成是在聊天调用之前 `tokio::spawn` 出去的，好让它的延迟藏在聊天调用
底下，assistant 的 message id 要到后面的 join 点才会真正出现。与其把审计
写入推迟到那个 join 点，合成器选择**先写自己的事件行、返回行 id**，随后把
这个 id 盖到 assistant 行的 `chat_messages.metadata.image.compose_event_id`
上。反向查找是 **assistant 行 → `compose_event_id` → 这张表**，绝不是反过来；
`chat_messages.metadata.image` 原有的 `compose_variant` / `compose_model` /
`compose_generation_id` 三个键保持不变。这个方向还让表对完全没有消息可挂的
调用方也保持可达（独立端点的 `session_id` 恒为 NULL 正是这个原因），并且
**在聊天路径上**扩大了覆盖面：因为 `build_delegated_image_prompt` 在返回给
调用方之前就写好了这一行——独立于聊天 SSE 流本身——一次聊天轮次里图片最终
没有发出去（客户端断连，或者调用返回之后才触发的 ghost 回退），这一行照样
会留下来——「模型调用已经付费，图片没有发出去」变得可见。**这个保证不延伸
到独立端点自己的流式模式**（`compose_endpoint_stream`）：它的
`record_compose_event` 调用是写在 SSE generator 内部的
（`routes/persona.rs::compose_stream`），客户端如果在 generator 走到某次写入
之前就断连，那一行照样会丢——即使那次调用已经计费了。该端点的非流式模式
（`compose_endpoint`）在 HTTP 响应返回之前就同步写完了，不受这个问题影响。

### `engine.chat_vision_events`

每一个带图片、**并且走到了文字回复路径**的聊天轮次一行，
记录这次 `chat_vision` describe 调用。没有图片的轮次不写任何行——
「带图片」是分母，文字轮次不算一次「漏掉的 describe」。压根没走到文字
回复路径的轮次同样不写：被 ghost 掉的轮次、
纯图片回复的轮次都会跳过这次写入——因为 describe 在这些路径上本来就不会
跑（在 ghost 轮次上跑一次 describe 只是白白多花一次调用的钱）。用这张表
算 describe 成功率时，分母要按「走到了文字回复路径的带图轮次」算，不是
所有带图轮次——不排除掉 ghost / 纯图片回复轮次的查询会高估
覆盖率。

这一行在 describe 运行的地方写：回复之前；或者当图片直接交给了回话模型
（[`vision_models`](model-config.zh.md#由回话模型自己看图)）时，在回复之后的
post-process 里。后一种轮次的用户行带 `metadata.image_seen: true`。这种轮次
如果在 post-process 开始之前就以 `error` 结束（回复链用尽且没有兜底话术可发，
或请求没能构造出来），用户行上有这个 key，这张表里没有行。

| 列 | 类型 | 含义 |
|---|---|---|
| `id` | `UUID` | |
| `user_id` | `UUID` | |
| `session_id` | `UUID?` | 一定会写入；只有在 0058 的 `ON DELETE SET NULL` 因 session 被删而触发时才为 NULL。 |
| `message_id` | `UUID?` | 携带这张图片的 `role='user'` 行。同上：一定会写入，那一行被删时置空。 |
| `status` | `TEXT` | `ok` \| `exhausted` \| `not_configured`。 |
| `image_url` | `TEXT` | |
| `vision` | `JSONB?` | 解析出的 describe 结果（`description` / `ocr_text` / `people` / `scene`）。成功时与 `chat_messages.metadata.vision` 重复——这份冗余的代价是可以接受的：不用 join `chat_messages` 建立分母，这张表就能直接回答「跑了多少次 describe、describe 的是什么、成功率多少」。 |
| `generation_id` | `TEXT?` | join 进 `engine.llm_generations` 的 key——应答的模型和它的 usage 都在那张表里——也是这一行为自己那次调用留下的全部记录。成功时有值；`exhausted` 时只要最后一次尝试有应答、只是内容不可用（`empty` / `unparseable` / `content_filter` / `blank_description` / `refusal_pattern`）也有值。只有压根没有应答回来时才是 NULL——provider 状态、传输断开或超时（`upstream_error` / `gateway_error`）——或者 `not_configured`（压根没发起调用）。 |
| `attempts` | `SMALLINT` | 实际调用了 `[primary, ...fallback]` 里多少个模型；`[tasks.chat_vision]` 未配置时为 `0`。 |
| `last_failure` | `TEXT?` | `status = "ok"` 或 `"not_configured"` 时为 NULL。取值：`upstream_error` \| `gateway_error` \| `empty` \| `unparseable` \| `content_filter` \| `blank_description` \| `refusal_pattern`——最后三个直接复用 `image_vision_invalidity` 现成的 reason 字符串。前两个是 v1.4.0 取代 `model_error` / `timeout` 的**指针值**，指明下面两列中哪一列存着逐 hop 的细节（见[失败的尝试](#失败的尝试llm_attempts--gateway_errors)）。 |
| `llm_attempts` | `JSONB?` | provider 应答了但报了失败的每一个 hop，`task = "chat_vision"`。一个都没有时为 NULL。 |
| `gateway_errors` | `JSONB?` | 我们通往 provider 的路断掉的每一个 hop。一个都没有时为 NULL。vision 的失败只审计在这里——它永远不会上聊天流的 `final` 帧：describe 是一个 fail-open 的前置阶段，整条链失败也只是让这一轮退成纯文本。 |
| `created_at` | `TIMESTAMPTZ` | |

**保留 `message_id`，故意打破与 `chat_images_events` 的对称。** 两张表的
结构本来就不一样：vision 是在 `role='user'` 行已经存在*之后*才跑的，
`message_id` 那时已经在手上，而且只有唯一一个调用点，不存在独立 vision
入口的可能。用户随附的文字**不会**在这里重复保存——`message_id` 指向
`chat_messages.content`，要看原文去那边查。

即使 describe 根本没跑，也会写一行——`not_configured`，`attempts = 0`——
因为这是 `chat_messages.metadata.vision` 缺失的三种原因之一，也是唯一能把
它和「describe 跑了但每个 chain 模型都失败了」（`exhausted`）区分开的办法。

### `engine.chat_video_events`

迁移 `0095`。[视频提示词合成器](model-config.zh.md#taskschat_video_prompt_compose--视频提示词合成器opt-in)的每个任务一行，
由 `POST /v2/comp/session/{session_id}/message/{message_id}/video/compose` 启动。
它和上面两张表不同，不是尽力而为的遥测：这一行就是任务本身，在路由返回之前插入，读取路由读的也是它。

| 列 | 类型 | 含义 |
|---|---|---|
| `id` | `UUID` | 路由使用的任务 id。 |
| `message_id` | `UUID` | 启动任务的那个图片回合。`NOT NULL`，`ON DELETE CASCADE`：没有了图，任务就不成立。 |
| `status` | `TEXT` | `pending` \| `ok` \| `exhausted`（有 CHECK）。读取路由把 `exhausted` 读作 `failed`，把放了太久的 `pending` 读作 `failed` / `abandoned`，都不改写这一行。 |
| `inputs` | `JSONB` | 模型拿到的内容：`{current_state, intimacy, said, caption, wanted, picture, image_attached}`，每个载荷段一个键（`[此刻状态]`、`[亲密]`、`[她随图说的话]`、`[配文]`、`[对方想看到的]`、`[画面]`），没发出去的段为 `""`。带了图片时 `picture` 是 `""`，因为这时不发 `[画面]`。图片的 URL 不落库。 |
| `prompt` | `TEXT?` | 模型写的提示词，即编码前返回给调用方的原文。只有 `status = "ok"` 时有值。 |
| `generation_id` | `TEXT?` | join 进 `engine.llm_generations` 的 key：`ok` 时是给出答案的那次调用；`exhausted` 时，最后一次尝试有应答但内容不可用就是它，传输失败或超时则为 NULL。 |
| `attempts` | `SMALLINT` | 实际调用了 `[primary, ...fallback]` 里多少个模型；`pending` 时为 `0`。 |
| `last_failure` | `TEXT?` | 最后一次尝试为什么失败，只有 `status = "exhausted"` 时有值：`empty` \| `empty_prompt` \| `upstream_error` \| `gateway_error`，与 `chat_images_events.last_failure` 是同一套词。读取路由把它作为任务的 `error` 返回。 |
| `llm_attempts` | `JSONB?` | provider 应答了但报了失败的每一个 hop，`task = "chat_video_prompt_compose"`。一个都没有时为 NULL。 |
| `gateway_errors` | `JSONB?` | 通往 provider 的路断掉的每一个 hop，超过 `timeout_secs` 的尝试也算。一个都没有时为 NULL。 |
| `created_at` | `TIMESTAMPTZ` | 任务被接受的时间。 |
| `finished_at` | `TIMESTAMPTZ?` | 模型链结束、这一行被关闭的时间；`pending` 时为 NULL。 |

**没有 user、session、instance 列。** 三者都能从 `message_id` 推出来，所以这一行不存；按用户查要经过 `chat_messages` 和 `chat_sessions` 去 join。删掉消息，或删掉它上面的 session，任务也跟着删掉。

**一直停在 `pending` 的行**是引擎停掉时还在跑的任务：重启会丢掉 task，也没有谁来改写这一行。模型链跑着的时候会话被归档、或用户被抹除，这一行同样停在 `pending`，因为关闭的那次写入只落在仍然有效的会话上。两种情况都在这一行超过整条链可能花的时间之后读作 `abandoned`。

**抹除**保留这些行，清空 `inputs`、`prompt` 和 `last_failure`（[Insights → 抹除](insights.zh.md#抹除)）。`inputs.said`、`.wanted` 和 `.picture` 原样保存着她的话、用户的话和画面主体。这张表没有配套的清理策略。

`message_id` 和 `generation_id` 都有索引。这张表对 `anon` 和 `authenticated` 收回了权限，开启了 RLS 且不带 policy，与 `0092` 建的表相同。

### PDE 判官的 payload

`engine.companion_decision_events` 记录一个 1:1 回合是怎么决定的。每个越过离线 ghost 和
[goodwill ghost](ghost-mechanics.zh.md#因-goodwill-而-ghost) 的 1:1 回合一行，有没有判官 prompt 都一样。它没有配套的清理策略。

行的 `status`、`payload` 和 `generation_id`：

| 这一轮 | `status` | `payload` |
|---|---|---|
| 判官答了 | `ok` | `{"action_response": "accept"\|"refuse"\|null, "picture": {"alone", "image_ref", "aspect_ratio"}\|null, "nudges": {…}\|null, "reasoning": "…"\|null}` |
| 问了判官，但没拿到可用的回答 | `empty`、`parse_error`、`upstream_error` 或 `gateway_error` | 返回的内容，形状见后面的表 |
| 没有要问的，或者没有判官 | `not_asked`，`generation_id` 为 `NULL` | `{"nudges": {…}\|null}` |

`nudges` 是这一轮为 `[this_turn]` 掷的骰子，没有掷时为 `null`。`action` 是她实际做的。`proposed_action` 为
`NULL`：判官回答的是一个问题，不提议动作。[按分数掷骰](ghost-mechanics.zh.md#掷骰)后没有得到回复的回合，是一行
`action = 'ghost'` 的 `not_asked`。

没拿到回答的运行：

| 结果 | `payload` |
|---|---|
| 内容无法解析，没有推理 | 原始内容字符串 |
| 内容无法解析，有推理 | `{"raw": "…", "reasoning": "…"}` |
| 没有内容（只有失败），有推理 | `{"reasoning": "…"}` |
| 没有内容，没有推理 | NULL |

**`inputs`** 是引擎为这一轮算出的状态和掷过的骰子。下面这些键里，判官的 prompt 只带 `needs`。

| 键 | 何时出现 | 含义 |
|---|---|---|
| `needs` | 总有 | 回合开始时她的需求和情绪，共十个档位，`[需求]` 行就是据此写的。还没有存下状态时为 `null`，没有判官 prompt 的部署上也是。 |
| `goodwill` | 总有 | 回合开始时这段关系的 [goodwill](affinity-model.zh.md#goodwill)。 |
| `goodwill_roll` | goodwill 掷骰作用于这一轮时 | 由它定下动作时是 `accept` 或 `refuse`；她离线而由它放行文字轮次时是 `offline_reply`。 |
| `fame` | 带动作的回合 | 回合开始时用户的 [fame](affinity-model.zh.md#fame)。动作既不带加成、也不是 `sex_together` 时，`goodwill_roll` 报告的是 goodwill 与 fame 合掷的那一掷。她经期里不戴套的 `sex_together`，`accept_chance` 里加上了高于 0 的 fame。 |
| `accept_chance` | goodwill 掷骰带加成的动作回合（`fkk` 确实让这一对脱了衣服，或性向相容的一对不戴套）、她经期里不戴套的 `sex_together`，以及[她的排卵日](life-events-needs.zh.md#她的排卵日)里的每个 `sex_together`，前提是这一掷掷了。规则或喜好掷骰已经定下的动作没有它 | 那一掷接受的概率，她的周期那部分在内。经期里它可以超过 1，那就必定接受。 |
| `refuse_chance` | 喜好掷骰被软化的动作回合 | 那一掷拒绝的概率。 |
| `ghost_chance`、`ghost_roll` | 为沉默掷过骰的回合 | 配置的概率，以及结果：`ghost` 或 `reply`。 |

亲密度档位、bond、chemistry、六个原始轴、`relationship_status` 和 `cold_war` 也在每一行的 `inputs` 里。

**动作由谁定下**不在这张表里，在 `chat_messages` 的用户行上：`metadata.action.decided_by`，与 `response` 并列。按下面的顺序取第一个成立的：

| `decided_by` | 答案来自 |
|---|---|
| `rule` | 引擎里拒绝这个动作的规则 |
| `period_roll` | 她经期时对动作掷的骰子；不戴套的 `sex_together` 从不掷 |
| `habit_roll` | 递给她用不着的东西时，或做等同于此的动作时掷的骰子 |
| `taste_roll` | 按角色卡上写的喜恶掷的骰子 |
| `goodwill_roll` | 按 goodwill，或按 goodwill 与 fame 掷的骰子 |
| `judge` | 判官 |
| `default` | 没有谁：判官没开、调用失败、超时或回答 `null`，动作按接受处理 |

这个值只存在库里，API 的任何响应都不带它。各个来源定下的占比：

```sql
SELECT metadata->'action'->>'decided_by'                                        AS decided_by,
       count(*)                                                                 AS actions,
       count(*) FILTER (WHERE metadata->'action'->>'response' = 'accept')       AS accepted,
       round(100.0 * count(*) / sum(count(*)) OVER (), 1)                       AS share_pct
FROM engine.chat_messages
WHERE role = 'user'
  AND (metadata->'action') ? 'decided_by'
  AND sent_at >= now() - interval '7 days'
GROUP BY 1 ORDER BY actions DESC;
```

调用回退到别的模型时，每次尝试的推理都会保留，按顺序拼接。判官只流出推理、没有内容时，等于没有回答；该行状态为 `empty`，payload 为 `{"reasoning": "…"}`。推理是调判官 `filter_prompt` 时的回放语料。

## 场景主管与场景秘书

迁移 `0092` 新建 `engine.chat_scene_events`，[场景主管](model-config.zh.md#taskspde_scene--场景主管opt-in)（`pde_scene`）或[场景秘书](model-config.zh.md#tasksscene_extraction--场景秘书opt-in)（`scene_extraction`）的每次调用一行。它是尽力而为的遥测，写法与图片链路的两张表相同：受 `AUDIT_WRITE_TIMEOUT` 约束，写失败或卡住只打一条 `warn!` 然后丢掉这一行，绝不影响这一轮。她在哪存在 `engine.chat_scene_state` 里，不在这里（见[存下的地方](model-config.zh.md#taskspde_scene--场景主管opt-in)），engine 不从这张表读回任何东西。两个任务都关闭时，这张表一直是空的。

| 列 | 类型 | 含义 |
|---|---|---|
| `id` | `UUID` | |
| `instance_id` | `UUID` | 角色实例。没有外键：这一行就靠它归属。 |
| `session_id` | `UUID?` | 聊天 session；`ON DELETE SET NULL`。 |
| `message_id` | `UUID?` | 这一轮回应的那条用户消息，两种 role 都是；`ON DELETE SET NULL`。 |
| `role` | `TEXT` | `director` \| `secretary`。 |
| `status` | `TEXT` | `ok`；整条链（或场景主管的时限）没给出答案时为 `exhausted`。 |
| `scene` | `TEXT?` | director 行是这一轮用上的场景，答案没给这一轮留下场景时（`used` 为 `"before"`）为空字符串 `''`；secretary 行是这一轮之后她所在的地方，它回答没什么可记（`（无）`）时为空字符串 `''`。没有答案时为 NULL。 |
| `payload` | `JSONB?` | 请求里发出去的各段，各放在自己的键下，提示词里显示 `（无）` 或没有这一段时记为 `""`。director 行：`{role, last_scene, current_state, just_now, time, action, transcript, latest}`，场景主管给出了答案时再加 `now`、`after`（答案里没有时为 `""`）和 `used`：`"now"`、`"after"`，或在开始一件一起做的事而没拿到 `after` 的那一轮为 `"before"`，即 `now` 被读作动作之前她在哪（见[这一轮的场景](model-config.zh.md#taskspde_scene--场景主管opt-in)）。secretary 行：`{role, last_scene, scene, current_state, time, user, reply}`。 |
| `generation_id` | `TEXT?` | 给出答案的那次尝试的，或最后一次有回应的尝试的；引用 `engine.llm_generations`，`ON DELETE SET NULL`。没有一次尝试有回应时为 NULL。 |
| `llm_attempts` | `JSONB?` | 这次调用里 provider 应答了但报了失败的尝试，`task = "pde_scene"` 或 `"scene_extraction"`。一个都没有时为 NULL——见[失败的尝试](#失败的尝试llm_attempts--gateway_errors)。 |
| `gateway_errors` | `JSONB?` | 通往 provider 的路径断掉的地方，超时也算。一个都没有时为 NULL。 |
| `created_at` | `TIMESTAMPTZ` | |

索引：`(instance_id, created_at DESC)`；`session_id`、`message_id`、`generation_id` 各一个。开了行级安全、没有任何 policy，所以在 Supabase 上只有 owner 和 `service_role` 能碰到它。

- **director 行**：一轮汇合了的每次调用写一行，即走到了回复或图片的 1:1 聊天回合。它的 `payload` 加上 `filter_prompt` 就是整个请求，可以拿另一份提示词重放。一轮没有回复也没有图片就结束时（ghost、出错），调用被取消，不写行，所以 `engine.llm_generations` 里一行 `pde_scene` 旁边可以没有场景行。场景主管失败的尝试也会进这一轮的 `final` 帧，排在判官的之后。
- **secretary 行**：整条链结束时写，而且只在 session 仍然有效时写：链跑着的时候 session 被归档或用户被抹除，就没有这一行。带地方的答案在同一个事务里存作她所在的地方，所以两者任一写失败就一起丢。没有答案的行，以及 `scene` 为空的 `ok` 行（秘书回答了 `（无）`），都不动存下的地方。它失败的尝试只留在这一行上。
- **这一轮的图**：场景主管定了场景的那一轮，它的图在 `chat_images_events` 里的那一行以 `inputs.place` 记下场景；场景主管没给出答案的那一轮，它的图有从之前带过来的地方时，以 `inputs.last_place` 记下。开始一件一起做的事而没拿到 `after` 的那一轮，它的图两样都不记。

**不读回。** 这张表的行都不驱动请求。两个任务的 `[上次所在]`、reply prompt 里的 `刚才所在` 那一行和图的 `[刚才所在]` 读的都是存下的地方：这一轮在它的 `final` 帧之前写下，场景秘书的答案替换它。唯一不是存下的地方的 `刚才所在`，是开始一件一起做的事的那一轮里场景主管自己的 `now`，取自手上的答案，不是从它的行里读的。

**删除与抹除。** 删掉一个 session 或一条消息只会把指针置空，行留着。抹除路由清空该用户各角色实例下每一行的 `scene` 和 `payload`，保留行和失败列（[Insights → 抹除](insights.zh.md#抹除)）。这张表没有配套的清理策略。

## 事件剧本

迁移 `0113` 新建 `engine.persona_event_scripts`，[事件编剧](model-config.zh.md#tasksevent_script--事件编剧opt-in)（`event_script`）每次调用一行。它和上面几张表不同，不只是遥测：回复和 `/open` 都从这里读剧本。

| 列 | 类型 | 含义 |
|---|---|---|
| `event_id` | `UUID` | 主键。`engine.persona_events` 的那一行；`ON DELETE CASCADE`。 |
| `status` | `TEXT` | `ok`；没有模型写出剧本时是 `exhausted`。 |
| `group_name` | `TEXT` | 写它的那个配置分组。 |
| `premise`、`beats` | `TEXT?`、`JSONB?` | 剧本；`beats` 是字符串数组。`ok` 行两者都有，`exhausted` 行两者都是 NULL。 |
| `generation_id` | `TEXT?` | 给出答案的那次尝试的，或最后一次得到回答的尝试的。 |
| `llm_attempts`、`gateway_errors` | `JSONB?` | 这次调用失败的尝试。 |
| `created_at` | `TIMESTAMPTZ` | |

**不成剧本的答案记在 `llm_attempts` 里，`http_status` 是 200**，消息是 `the answer is no script`。供应商确实回答了，所以不要只按状态码把它算成供应商报错。

调用结束前会话已归档、或用户已被抹除的，不写行；它的 generation 仍在 `engine.llm_generations` 里。归档和抹除会删掉已经写下的行。

`engine.persona_event_beats`（`event_id`、`beat`、`message_id`）记哪几拍已经演过、由哪条消息演的。两张表都开启行级安全，且没有策略。

## 群聊导演

群聊轮次用一次 `group_director` 调用取代 `pde_decision` 判官。

- **`companion_decision_events`** 里 `session_id` 是群 session 的行就是导演的裁决，每轮一行。`status` 沿用 PDE 的取值集（`ok` / `empty` / `parse_error` / `upstream_error` / `gateway_error`），因此这些行可以直接给出导演的成功率与兜底率。`action` 和 `proposed_action` 为 NULL。
- **`payload`** 是解析后的裁决，外加一个 `reasoning` 键，存完整的推理文本（模型没返回推理时为 NULL）。它是调导演 `filter_prompt` 时的回放语料。
- **`inputs`** 记录导演当时看到的名单（句柄、成员 session id、Bond 与 Chemistry 的 key、档位）、本轮是否可发图，以及点名。
- **`llm_generations.task = 'group_director'`** 对应导演那次调用；群 session 上的 `chat_companion` 行是各发言者。决策行的 `generation_id` 指向导演调用。
- `[tasks.group_director]` 缺失时不写决策行：走的是规则兜底。

## 可观测性

`record_generation`——引擎里每一个 LLM 调用点都会走它——会打一条 info 级别的
`openrouter: call completed` 日志，带 `generation_id` / `model` / `served_model` 以及
best-effort 解析出来的 token / cost，并把同样的事实落成一行（见上面的
[LLM 生成记录表](#llm-生成记录表)）。`chat_companion` 额外还有一条
per-attempt 的 `stream_metrics` 事件（`model` / `attempt` / `ttft_ms` /
`total_ms` / `outcome`），是其它任务——包括 `chat_voice`——都没有的：那条
日志说的是单次尝试的流式耗时，不是生成身份，比这张表出现得更早。`audit`
对象本身不写入日志——它只转发给上游，从不回写进引擎日志。

## 为什么不持久化？

引擎的 persona / chat / affinity 表是长期契约。Audit 上下文有意做成
短暂的，让 caller 可以自由实验 `user` hash、metadata schema、不同
deployment 的 analytics，不污染引擎表也不需要 migration。
