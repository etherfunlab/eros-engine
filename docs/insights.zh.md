# 洞察

[English](insights.md) · [中文](insights.zh.md)

引擎从用户打的字里读出**观念**：用户怎样看待人和事，以他的扮演所表现的为准。一条观念是一句话，例如「用户看重说到做到」。模型分批读用户的行，返回对这个用户观念列表的操作。引擎检查每个操作的格式，存下哪些行支持、哪些行反对每条观念，再据此算出这条观念有多可信。

- [抽取的每一行](#抽取哪些行)都当作角色扮演，不区分哪句是真话、哪句是演的；一个人选择怎么演，本身就是观念要描述的东西。
- 模型不给可信档位。档位在每次读取时由证据算出，任何地方都不存。
- **观念属于用户，不属于某个角色。** 从用户对一个角色说的话里读出的观念，这个用户的任何角色都可以用到，只受[门控](#聊天-prompt)限制，部署这样设定时还要看[观念需要的来源](#聊天-prompt)。

用户说过的自身处境（工作、家庭、健康、眼下的事）不是观念，属于[记忆](memory-layers.zh.md)。引擎在任何地方都不抽取职业、学历、性格特质或 MBTI 这类字段。

```
用户打的行：跨所有角色，从抽取游标之后开始
   │
   ├─ view_extraction     system = filter_prompt（部署自有）
   │   → {"ops": [support | oppose | add | revise, …]}      审计行  engine.view_extraction_events
   │
   ├─ 检查                每个操作单独检查；不合格的丢弃并计数
   │
   ├─ 写入                engine.user_views           category、statement
   │                      engine.user_view_evidence   观念、消息、stance、strength
   │
   └─ 每次读取时          证据 → 场景 → 净值 → 档位：past、low、mid、high
         ├─ 聊天 prompt 与语音    mid 和 high
         ├─ 用户本人的列表        所有档位，附场景
         └─ 导出                  所有档位
```

配置里没有 `[tasks.view_extraction]` 段时，抽取是关闭的：什么都不读，也没有观念进入 prompt。有这个段时，每个用户的历史都会从头读起，调用要付费，除非先把游标移走（见[回填](#回填)）。

## 观念与证据

`engine.user_views` 每条观念一行：

| 列 | 含义 |
|----|------|
| `id` | 行 id。 |
| `user_id` | 谁的观念。无外键。 |
| `category` | 下面七个类别之一。 |
| `statement` | 观念本身，一句话。 |
| `created_at`、`updated_at` | 陈述改动或新增证据时，`updated_at` 前移。 |

`engine.user_view_evidence` 记录每条观念依据哪些消息：消息 id、支持还是反对、强度，不存原文。主键是 `(view_id, message_id, stance)`：

| 列 | 含义 |
|----|------|
| `view_id` | 观念。`ON DELETE CASCADE`。 |
| `message_id` | `engine.chat_messages` 里用户的消息。`ON DELETE CASCADE`。 |
| `stance` | `support` 或 `oppose`。 |
| `strength` | `weak`、`strong` 或 `stated`。 |

证据里没有原文、角色和日期，这三样都由消息给出。两张表都不存档位。两张表都启用了行级安全，不设 policy。

类别由引擎固定：

| 类别 | 关于什么 |
|------|----------|
| `values` | 什么更重要，为它愿意放弃什么。 |
| `love` | 亲密关系应该是什么样。 |
| `life` | 怎样算过得好；工作、成败、自由、冒险。 |
| `friendship` | 怎么对待别人。 |
| `world` | 社会与人性如何运作，包括政治与宗教立场。 |
| `kink` | 性偏好与性观念。 |
| `taste` | 觉得什么样的人、画面、文字和故事美或丑。 |

类别名归引擎。每一类具体包括什么，由部署的 prompt 告诉模型；上表的说明依据的是示例 prompt。

## 一条观念有多可信

证据按**场景**计数。一个场景是一个角色在一个 UTC 日。群聊会话没有角色，每个群聊会话各算一个独立的角色，所以它一天里的行合成一个场景。

- 一个场景里不管有多少行支持同一条观念，都只算一次，强度取最强的一行（`stated` 强于 `strong`，`strong` 强于 `weak`）。反对的一侧也一样。
- 每个角色在每一侧至多计入 `scenes_per_persona` 个场景，先取最强的。
- **净值**是封顶之后的支持场景数减去反对场景数。
- 强度为 `strong` 或 `stated` 的场景是**强场景**。

| 档位 | 条件 |
|------|------|
| `past` | 净值不大于 0。 |
| `low` | 净值至少为 1，但低于 `mid_from`。 |
| `mid` | 净值至少为 `mid_from`，又没到 `high`。 |
| `high` | 净值至少为 `high_from`，并且强场景在支持场景中的占比不低于 `high_strong_share`。 |

净值至少为 1、又有 `stated` 支持场景的观念，档位不低于 `stated_floor`。

用示例值算三个例子（`scenes_per_persona = 2`、`mid_from = 2`、`high_from = 4`、`high_strong_share = 0.5`、`stated_floor = "mid"`）：

| 证据 | 支持 | 反对 | 净值 | 档位 |
|------|------|------|------|------|
| **封顶。** 角色 A 有三天支持（`strong`、`weak`、`weak`），角色 B 有一天（`weak`）。 | 3：A 的第三天超出上限 | 0 | 3 | `mid`。支持的日子有四天，净值却到不了 4。 |
| **有反对场景。** A 有两天支持（`strong`、`strong`），B 有两天（`strong`、`weak`），C 有一天反对（`weak`）。 | 4，其中 3 个强场景 | 1 | 3 | `mid`。没有 C 的那个场景时，净值为 4，4 个里有 3 个强场景，就是 `high`。 |
| **直接说出来的一行。** A 有一天支持，其中一行把立场直接说了出来（`stated`）。 | 1 | 0 | 1 | `mid`。只看数量是 `low`，`stated_floor` 把它抬了上来。如果 B 再有一个反对场景，净值为 0，档位就是 `past`：保底要求净值至少为 1。 |

在一个生产部署上做过回放：`low`、`mid`、`high` 的观念在留出的场景里再次出现的比例是 16%、33% 和 56%，换成另一个用户的观念则是 6%、17% 和 31%。档位的高低顺序是对的，但 `high` 远不等于确定。这次回放没能把 `friendship` 的观念与对照区分开，`stated` 行与 `stated_floor` 也不在回放之内。

## 抽取

每个用户同一时间只有一个抽取任务，覆盖他的所有角色。抽取状态是该用户 `engine.user_metadata` 行上的四列：`views_read_through`（游标，一个时间戳）、`views_claimed_at`（正在进行的那次运行）、`views_failures`（连续失败次数）和 `views_presses_after`（用户本人上次删除观念的时间，从未删过时为 `NULL`）。未读行从游标起现数，不另存计数。

### 抽取哪些行

一行是用户任何未归档会话里 `role = 'user'` 且文字非空白的消息：文本、语音、群聊，以及约会里的消息。

| 消息 | 是否抽取 |
|------|----------|
| 带有打字内容的动作 | 读，算一行。 |
| 没有打字的动作 | 不读。反复按的动作可以作为[按钮习惯](#按钮习惯)出现。 |
| 动作自身字段里的文字 | 不读。 |
| v3.4 之前由产品问答回答的提问 | 不读。 |
| 改图指令（`metadata.image_edit = true`） | 不读。 |
| 已归档会话里的行 | 不读。 |

迁移 `0106` 给库里已有的改图指令补上 `metadata.image_edit`：引用了某条消息、又没有 `client_msg_id` 的用户行。

### 何时运行

- **轮后触发。** 1:1 文本轮与群聊轮后处理的最后一步。未读行达到 `batch_lines` 时运行一次，不占用回复路径。
- **闲置触发。** 清扫器每隔 `VIEW_EXTRACTION_TICK_SECS` 醒来，取至多 `VIEW_EXTRACTION_BATCH` 个用户。条件是已闲置 `idle_secs`、在游标之后有过活动，并且至少有 `idle_min_lines` 行未读。闲置最久的优先，每人运行一次。

语音轮、她没有回复的轮次，以及她主动发出的消息，都不会触发轮后运行。前两种情况里用户的行，要等他的下一个文本轮或群聊轮，或者等清扫器。

一次运行读最旧的 `batch_lines` 行未读，再加上与最后一行时间戳相同的所有行。所以，历史早于这个任务的用户会**从头读起**，每次触发读一批，直到游标追上。

### 模型看到什么

`filter_prompt` 是 system 消息。引擎拼出一条用户消息，下面的内容是虚构的：

```
【已有观念】
1 [love] 用户在亲密关系里看重坦白
2 [life] 用户觉得工作只是谋生

【用户新打的字】
〔AI：你今天怎么这么晚才来？〕
[1] 2026-12-20 角色A 用户：加班，不过我不想拿这个当借口
〔AI：先别急，今天我想先聊聊天。〕
[2] 2026-12-20 角色A（AI 刚拒绝了用户） 用户：好，那我等你愿意的时候
〔AI：周末你真的会来吗？〕
[3] 2026-12-21 角色B 用户：答应了就要做到

【按钮习惯】
[4] 和 AI 舌吻：提出 12 次，分 5 天；AI 答应 9 次，没答应 3 次；没答应后在同一会话里又提出 2 次；最近 2026-12-20
```

- `【已有观念】` 是该用户已存的观念，带编号，从旧到新，不带档位。一条都没有时写 `（还没有）`。
- `【用户新打的字】` 是这批行，带编号、UTC 日期，以及只在这条消息内有效的角色字母。
- `〔AI：…〕` 是同一会话里这一行之前角色最后说的话，截到 `context_chars`。只要前一句回复不同，每行前面都有一条；中间没有回复的几行共用一条，放在第一行之前。它是上下文，不是依据。
- `（AI 刚拒绝了用户）` 表示用户在该会话里的上一条消息（打字或按钮）被拒绝了。例子里那条消息是第 1 行与第 2 行之间的一次按钮点击，它本身不算一行。
- `【按钮习惯】` 接着行的编号往下排。没有习惯时，这一块不出现。

### 按钮习惯

没有打字的动作按钮不算一行，单独按一次也说明不了什么。反复按的动作会被数成措辞固定的一行，每种动作一行。

- **计数的动作：** `touch`、`lick`、`french_kiss`、`tease`、`ask_massage`、`strip`、`ask_strip`、`lingerie` 与 `sexy_pajamas` 两种 `ask_wear`、`sex_together`、`body_wash_together`、`hot_tub_together`。
- **算习惯的门槛：** 同一种动作至少 5 次，分布在至少 2 个 UTC 日。用户的所有会话一起算，同时打了字的也算。
- **时间窗**从 60 天前开始，或从用户本人上次[删除观念](#删除观念消息或关系)的那一刻开始，取较晚的一个。那一刻及之前的点击不计。删除会让该用户的所有习惯重新计数，不只是那条观念背后的习惯。
- 每次运行都在这个时间窗内重新数一遍习惯，不受游标影响。
- 所有点击都在已归档会话里的习惯不显示。
- 引用习惯的操作，会在每个角色每天的第一次点击上写证据，强度一律是 `weak`，不管模型给了什么强度。只有点击时，观念到不了 `high`。

### 操作与检查

回复是一个 JSON 对象：

```json
{"ops": [
  {"op": "support", "view": 1, "strength": "strong", "lines": [3]},
  {"op": "revise", "view": 2, "merge": null, "statement": "用户觉得工作只是谋生，但答应的事会做完", "strength": "weak", "lines": [1]},
  {"op": "oppose", "view": 1, "strength": "weak", "lines": [1]},
  {"op": "add", "category": "values", "statement": "用户看重说到做到", "strength": "stated", "lines": [3]}
]}
```

| 操作 | 效果 |
|------|------|
| `support` | 引用的行存为这条观念的支持证据。 |
| `oppose` | 引用的行存为反对证据。 |
| `add` | 新增一条观念，引用的行是它的支持证据。 |
| `revise` | 换上新的陈述，引用的行存为支持证据。带 `merge` 时，被点名的那条观念的证据并入这一条（来自已归档会话的证据除外），那条观念随即删除。 |

每个操作单独检查。不合格的丢弃，并按原因计数；其余照常生效。

| 原因 | 何时拒绝 |
|------|----------|
| `unknown_op` | `op` 不是这四种之一。 |
| `strength` | `strength` 不是 `weak`、`strong` 或 `stated`。 |
| `lines` | `lines` 为空，或含有不是行号、也不是习惯编号的值。 |
| `statement` | `add` 或 `revise` 的陈述为空白、超过 `statement_max_chars`，或含有控制字符。 |
| `category` | `add` 的类别不在七类之内。 |
| `duplicate` | `add` 的句子在该类别里已有一模一样的。 |
| `view` | 编号对不上任何已存的观念。 |
| `merge` | 编号对不上任何已存的观念，或就是这条观念自己。 |
| `full` | 列表已到 `max_views`，又没有哪条观念可以为这个 `add` 淘汰（见[下文](#操作与检查)）。 |

同一行在一条观念的同一侧被引用两次时，保留较强的强度。运行途中所在会话被归档的行不会成为证据；没有任何行可引用的 `add` 不写入。引用的行全部失效的 `revise` 也不生效，它带的 `merge` 同样不生效。

**淘汰。** 列表已有 `max_views` 条时，`add` 要先腾出位置，依次是：

1. 移除 `low` 或 `past` 观念中最新证据最旧的那一条，不管它是哪一类。
2. 每条都是 `mid` 或 `high` 时，按类别数一遍列表，同一份回复里先前新增的也算。如果这个 `add` 的类别比最大的类别至少少两条，就从最大的类别里移除档位最低的那一条，档位相同的取最新证据最旧的。有几个类别并列最大时，在它们全部之中挑。
3. 否则这个 `add` 以 `full` 被拒绝。

「至少少两条」保证换过之后，较小的类别仍不会变成较大的那个，所以两个条数相近的类别不会轮流淘汰对方。被移除的观念，证据一并删除。同一份回复里先前新增的观念也可能是被移除的那一条。

这些检查只管格式。一句陈述是不是对所引各行的合理解读，由模型判断。

### 失败

以下情况算失败：调用失败或超时，回复里没有 `ops` 数组，回复因长度被截断（`finish_reason = "length"`），或写入失败。游标留在原处，下一次触发再读这一批。

**连续第三次失败会让游标越过这一批**，计数重新开始。这些行在失败的几次运行里已经发给过模型，之后不再重试。

无法使用的回复，其原文不保存在任何地方。日志里的一条警告会记下它的长度和 `finish_reason`。

### 每个用户同时只有一次运行

一次运行先通过 `views_claimed_at` 认领用户，再开始读，所以两个触发不会同时处理一个用户。认领在模型调用之前刷新一次，超过 600 秒的认领可以被接手。写入、移动游标和释放认领在同一个事务里完成，而且只在认领仍然有效时进行。

## 观念用在哪里

### 聊天 prompt

观念排在 `[user_profile]` 段的最前面，在共享记忆之前：

```
他的观念（用来理解他；不要复述，也不要为了迎合而附和）：
- 用户看重说到做到
- 似乎：用户觉得工作只是谋生
```

只发送 `high` 和 `mid` 的观念。`mid` 观念以 `似乎：` 开头。这一轮能用的观念按类别轮流取：第一轮取每一类的第一条，第二轮取每一类的第二条，直到各类都取完。同一类之内、同一轮取到的各条之间，都是 `high` 排在 `mid` 前面；同一档位内，证据最新的在前，其次是创建较晚的，再次是 id 较大的。各行按取到的顺序写进 prompt。所有行共用 `prompt_chars` 个字符的预算，放不下的行跳过，继续试下一行。

请求的 `memory_scope` 决定这一轮能用哪一组类别：

| `memory_scope` | 观念 |
|----------------|------|
| `full` | 全部 |
| `neutral_and_relationship`（默认） | 中性 |
| `relationship_only` | 无 |
| `neutral_only` | 中性 |
| `insights_only` | 全部 |
| `none` | 无 |

在这一组之内，`love` 与 `kink` 还要看这段关系的 chemistry 线（[affinity-model.zh.md](affinity-model.zh.md)）：

| 类别 | 所在的组 | 亲密度 |
|------|----------|--------|
| `values`、`life`、`friendship`、`world`、`taste` | 中性与全部 | 不设门控 |
| `love` | 全部 | chemistry 第 2 档 |
| `kink` | 全部 | chemistry 第 4 档 |

**按来源与概率（opt-in）。** [`[tasks.view_extraction.injection]`](model-config.zh.md#tasksview_extractioninjection--观念按来源与概率注入opt-in) 在选行之前加一个条件，在选行之后加一次掷骰。

*观念需要的来源。* 一条观念对某个角色可用，要么这个角色是它的来源之一，要么它至少有 `min_sources` 个来源。

- 来源是在支持一侧有证据的角色实例，或群聊会话。不管有多少天，一个来源只算一次。反对的一侧不算来源。
- 在群聊会话里回复的席位，算在以这个会话为来源的观念的来源之内。到了同一个角色的 1:1 聊天里，这个会话和别的来源一样，不算这个角色自己的。
- 不可用的观念不参与各类别的轮流，也不占预算。

*掷骰。* 为这一轮选中的每一行，按一个概率显示。每行各掷一次：文字聊天的每次回复（群聊席位也在内）和她主动发出的每条消息都重新掷，[语音](#语音)整通电话只掷一次。没掷中的行不显示，也没有别的行补上。概率是

```
min(1, base_max × i / 6 + lift_max × max(goodwill, 0))
```

`i` 是 chemistry 线的档位从最低一档数起的序号，所以基础概率从 `0` 到 `base_max` 逐档等量上升。没有亲密度记录的组合按第 1 档算。以示例配置里的 `base_max = 0.5` 为例：

| chemistry 档位 | −2 | −1 | 1 | 2 | 3 | 4 | 5 |
|----------------|----|----|---|---|---|---|---|
| `i` | 0 | 1 | 2 | 3 | 4 | 5 | 6 |
| 基础概率 | 0 | 0.083 | 0.167 | 0.25 | 0.333 | 0.417 | 0.5 |

- `goodwill` 是这段关系的 [goodwill](affinity-model.zh.md#goodwill)。低于 `0` 时不会从基础概率里扣。
- 选中的行一条都没掷中时，prompt 仍然不会写她刚认识他。用户的观念没有一条可用、因而无从选行时，按没有观念的用户处理。

没有这张表时，观念对 `memory_scope` 与亲密度放行的每个角色都可用，选中的行全部显示。

`emotional`、`erotic`、`drowsy` 三种语气的回复没有 `[user_profile]` 段，也就不带观念。群聊里的每个席位按自己与用户的亲密度读观念。回复之前运行的判官不读观念。

### 语音

语音会话的第一轮把观念冻结进 `chat_sessions.metadata.voice_bootstrap`：该轮 `memory_scope` 放行的行（已排好序），以及预算。配置了 [`[tasks.view_extraction.injection]`](#聊天-prompt) 时，掷骰就在这一轮做，整通电话只有这一次：从对这通电话的角色可用的观念里为这一轮选中的行，按这一轮的 chemistry 档位和 goodwill 掷，只冻结掷中的行。同一份快照里还有处境与健康行、界限、关系弧线、上次通话的末尾文字，以及她的余留影响与需求。之后每一轮只发送冻结的观念里被当轮的 `memory_scope` 和当时的亲密度放行的那些，放在 `[关于他]` 下，不再掷。没有这张表时冻结的快照，发送时不掷，也不查来源，通话期间加上这张表也一样。界限、处境行和弧线不再重新判断：之后的每一轮都按冻结时的样子发送，不管当轮的 `memory_scope` 是什么（见 [memory-layers.zh.md](memory-layers.zh.md#语音轮次)）。

冻结的观念不跟随之后的变化。通话期间被改写或删除的观念，仍按冻结时的样子发送，直到这通电话结束。通话结束后，这份副本留在会话的 metadata 里；其中的观念或记忆被删除、关系被归档，它都还在，只有[抹除](#抹除)会移除它。

### 用户本人的列表

`GET /v2/comp/user/{user_id}/views` 列出用户自己的观念。路径里的 `user_id` 必须与 token 一致，否则 403。所有档位都列出，最新创建的在前，一次返回，不分页：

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
        {"instance_id": "b2a1c9de-6f0e-4d0c-8a55-2f1f0c7e9d31", "session_id": null, "day": "2026-12-21", "strength": "strong", "stance": "support"},
        {"instance_id": null, "session_id": "4c8e7f10-91ab-4c6d-b0e2-6a7d3f5e8c02", "day": "2026-12-17", "strength": "weak", "stance": "support"}
      ]
    }
  ]
}
```

`scenes` 列出每一个场景，日期新的在前，不按角色封顶，所以 `net` 可能小于按列表数出来的结果。群聊里的场景用 `session_id` 代替 `instance_id`。配置里没有 `[tasks.view_extraction]` 段时，`level` 与 `net` 都是 `null`。

`DELETE /v2/comp/user/{user_id}/views/{view_id}` 删除一条观念，见[下文](#删除观念消息或关系)。两条路由见 [api-reference.zh.md](api-reference.zh.md#get-v2compuseruser_idviews)。

## 小传

每个用户一小段文字，说明这是个怎样的人，给没见过这位用户的读者看。配置里有 [`[tasks.auto_bio]`](model-config.zh.md#tasksauto_bio--用户小传opt-in) 段才会写。

**材料。** 最新的 60 条共享[记忆](memory-layers.zh.md)（部署列出了[可召回的 domain](memory-layers.zh.md#召回) 时只取列出的），加上至多 40 条观念，`high` 排在 `mid` 前面。界限、处境和健康从不写进去。`kink` 类观念也不写，除非部署点名要这一类：小传是一整段，每个读者读到的都是全文。

**每次都整段重写**，只看当时还在的行。模型看不到上一版，所以用户删掉的内容不会从旧文里带回来。

**何时写。** 清扫器对每个用户每天最多看一次，材料或 prompt 相比上次有变化才调用模型。材料不到 `min_sources` 条（默认 8）的用户没有小传。调用失败时保留旧文，第二天再试。

**删除即清空。** 用户删掉一条共享记忆或一条观念时，小传在同一个事务里清空，下一次清扫重写，通常在几分钟之内。那一刻正在写的那份会作废。

**谁来读。** [世界导演](world-system.zh.md#导演回合)，用来挑选这位用户会感兴趣的际遇；以及通过 [`GET /svc/v1/bios/changes`](api-reference.zh.md#get-svcv1bioschanges) 读取的下游服务。聊天回复不读它。

它存在用户的 `engine.user_metadata` 行上：`bio`、`bio_sources`（所用材料的摘要值）、`bio_changed_at`（上次写成或清空的时间）和 `bio_tried_at`（上次查看的时间，也是一次运行的认领）。[抹除](#抹除)会连同这一行一起删掉。

## 导出与删除

`/svc/v1/*` 分成几棵子树，每棵有自己的 secret 和请求头：

| Secret | 请求头 | 路由 |
|--------|--------|------|
| `VIEWS_EXPORT_SECRET` | `x-views-export-secret` | `GET /svc/v1/views/changes`、`GET /svc/v1/views/deletions`、`GET /svc/v1/bios/changes` |
| `INSIGHTS_EXPORT_SECRET` | `x-insights-export-secret` | `GET /svc/v1/memories/changes`、`GET /svc/v1/insights/deletions` |
| 以上两者任一 | 各自的请求头 | `GET /svc/v1/rows/deletions` |
| `USER_ERASE_SECRET` | `x-user-erase-secret` | `POST /svc/v1/users/{user_id}/erase`（[抹除](#抹除)） |
| `GENOME_WRITE_SECRET` | `x-genome-write-secret` | [API 参考](api-reference.zh.md#post-svcv1genomes) |

secret 会 trim，空白视为未设置，少于 32 字节拒绝启动。没有密钥的子树与任何未知路径一样返回 404。已挂载的子树，secret 缺失或错误返回 403。

**`SUPER_SECRET` 与 `ADMIN_SECRET` 也能打开观念子树。** 设置了其中任何一个的部署，即使没有设置 `VIEWS_EXPORT_SECRET`，也会提供这些观念路由。调用方把主密钥放在同一个请求头里。

观念有单独的 secret，是因为 `world` 包含政治与宗教立场。导出包含全部七个类别和全部四个档位。

- **观念导出。** `GET /svc/v1/views/changes` 按 `(updated_at, id)` 遍历 `user_views`。一行包含 `id`、`user_id`、`category`、`statement`、`level` 和 `updated_at`。场景与 `net` 留在引擎内部。没有 `[tasks.view_extraction]` 段时，`level` 为 `null`。
- **记忆导出。** `GET /svc/v1/memories/changes` 遍历抽取出的共享记忆（[memory-layers.zh.md](memory-layers.zh.md)）。
- **小传导出。** `GET /svc/v1/bios/changes` 按 `(bio_changed_at, user_id)` 遍历[小传](#小传)；`bio: null` 表示已清空。
- **用户抹除。** `GET /svc/v1/views/deletions` 与 `GET /svc/v1/insights/deletions` 是同一条流，分属两个 secret：每个被抹除的用户一条 `{user_id, erased_at}`。镜像要删掉为该用户保存的一切。
- **行删除。** `GET /svc/v1/rows/deletions` 给出墓碑 `{kind, id, deleted_at}`。用户本人删除一条观念、抽取时淘汰或合并掉一条观念，会写一条 `view`。用户本人删除一条记忆，会写一条 `memory`；迁移 `0105` 移到私有层或删除的每条抽取记忆，也各写了一条。抹除和归档关系都不写。这条流不按 secret 过滤。镜像跳过自己不保存的 `kind`；对自己保存的 `kind`，每个 `id` 都要记为已删除，手里没有这一行也要记，这样更早取到的 changes 页就不会把它带回来。

**镜像观念的消费方必须遵守这两条删除流。** changes 流无法报告一行已经不存在；抹除不写行墓碑，只在用户流上通知。

**导出的 `level` 可能滞后。** 陈述改动或新增证据时，`updated_at` 前移。证据减少时（消息被删、关系被归档）它不动，档位规则改变时也不动。镜像里的档位会停在原来的值，直到这条观念再次被改动。补救办法是从头重新遍历这条流。改过阈值之后，以及增删这个任务段之后，都要这样做。prompt 与用户本人的列表在读取时现算档位，不会滞后。

`updated_at` 是写入事务的开始时间，所以续接的轮询方要从上次最后一行往前退几秒开始。分页与形状见 [api-reference.zh.md](api-reference.zh.md#服務端點)。

## 删除观念、消息或关系

| 删除什么 | 证据 | 观念 |
|----------|------|------|
| 用户本人删除一条观念 | 一并删除 | 删除，并写一条 `view` 墓碑。 |
| 删除一条消息 | 这条消息的证据消失 | 保留 |
| 归档一段关系 | 这段关系各会话的证据删除 | **保留** |
| 解散一个群 | **保留，并继续计数** | 保留 |
| [抹除](#抹除)用户 | 随观念删除 | 删除。只写用户自己的墓碑，不逐条写。 |

**删除一条观念**返回 `204`；id 不是该用户的观念时返回 `404`，重复删除也是。它所依据的聊天记录保留。删除还会写下 `views_presses_after`，让[按钮习惯](#按钮习惯)重新计数。淘汰、合并、归档和删除消息都不会写它。

| 删除之后 | 会不会让观念回来？ |
|---|---|
| 删除之后打的行 | 会 |
| 删除之前打的、还没读过的行 | 会，这些行仍会被读。 |
| 删除之后的点击 | 会，次数够得上习惯时。 |
| 已读过的行 | 不会，游标不会往回移。 |
| 删除之前的点击 | 不会，不会再计数。例外是用户删除时已经在进行的那次运行：它已经读到较早的点击，仍可能写入据此得出的结果。 |

回来的观念是一条新 id 的新行。正在进行的语音通话会继续发送被删除的观念，直到通话结束（见[语音](#语音)）。被删除的句子还留在每个冻结过它的语音会话的 metadata 里，已结束的会话也一样，直到用户被抹除。

**归档一段关系，不会清掉从中读出的观念。** prompt 与用户本人的列表用剩下的证据计算档位。句子保留：只依据这段关系的观念会列为 `past`（没有配置这个任务时，`level` 与 `net` 为 `null`），不再进入之后拼出的任何 prompt；正在进行的语音通话仍用它冻结的内容。它一直留在用户本人的列表和导出里，直到用户删除它、它被淘汰或被合并掉，或者用户被抹除。之后有了新证据，档位可能回升。还有其他角色支持的观念继续使用，档位由那些角色的证据决定。归档关系不影响群聊会话里的证据。

**解散一个群与归档一段关系不同。** `DELETE /v2/comp/group/{group_id}` 只把群聊会话标为已归档。群里各行给出的证据保留，档位也保持原样。还没读过的行不会再读。群里的消息被删除时，这些证据随之消失。合并也不会把它们带过去：合并只带走来自未归档会话的证据，所在的观念被合并到另一条时，这些证据随它一起删除。

删除消息和归档都不移动 `updated_at`，所以这两种情况下[导出的档位](#导出与删除)都会滞后。

## 抹除

`POST /svc/v1/users/{user_id}/erase` 只在设置了 `USER_ERASE_SECRET` 或 `SUPER_SECRET` 时挂载，删除下面列出的派生表，清空随后列出的审计行与状态行的内容，其余留给调用方（见[抹除留下什么](#抹除留下什么)）。它与导出 secret 分开，这样即使部署从不启用任何导出，抹除也能用。一次调用分两个事务完成：先单独提交墓碑，再删除、清空，并把 `erased_at` 往前移。

**删除**（行被移除）：

| 表 | 范围 |
|----|------|
| `user_metadata`（该用户的 [fame](affinity-model.zh.md#fame)、[小传](#小传)与观念抽取的状态；最先删，因为这一步会等待正在写入的观念抽取）、`user_views`（证据随观念一起删除） | `user_id` |
| `companion_memories` | `user_id`（共享层与私有层） |
| `world_memories`、`world_states`、`world_enrollments`、`world_posts`（评论随帖子一起走）、`persona_story_insights`、`persona_story_memories`、`persona_story_events` | `owner_uid` |
| `persona_philia_events`、`persona_philias`、`persona_friths`（[角色之间的关系](world-system.zh.md#角色之间的关系)） | 该用户的角色实例 |
| `chat_scene_state`（她存下的地方和穿着） | 该用户的角色实例（`persona_instances.owner_uid`） |
| `persona_event_beats`，然后 `persona_event_scripts`（[她的事件的剧本](life-events-needs.zh.md#事件的剧本)） | 该用户角色实例的事件 |
| `relationship_scan_state`（四张里最先删：关系扫描的写入会在行锁下检查它，所以进行中的写入先落地、再被后面的删除删掉，之后才到的写入什么都不写）、`relationship_episodes`、`relationship_arcs`、`relationship_journal` | 该用户的角色实例 |

**清空**（行保留 id 和时间戳，内容清除）：

| 表 | 清除的内容 |
|----|-----------|
| `companion_decision_events` | `payload` |
| `chat_images_events` | `inputs`、`subject`、`caption`、`composed_prompt`、`last_failure` |
| `chat_vision_events` | `vision`、`image_url`、`last_failure` |
| `chat_video_events` | `inputs`、`prompt`、`last_failure`（经该用户各会话的消息限定范围） |
| `chat_scene_events` | `scene`、`payload`（通过该用户的角色实例限定范围）；行保留失败列 |
| `companion_affinity` | `feeling_clause`、`feeling_clause_at`；数值是关系，不是人 |
| `companion_affinity_events` | `context` |
| `chat_sessions` | `metadata` 里的 `voice_bootstrap` 键：语音会话冻结的快照，含观念、处境行、界限、关系弧线、上次通话的末尾文字，以及她的余留影响与需求。行的其余部分保留。 |

**写入：** 向 `engine.user_erasures (user_id, erased_at)` upsert 一行，它为两条用户抹除路由供数据，也标记该用户已不在（见下）。

响应是 `{user_id, erased_at, deleted: {table: n}, blanked: {table: n}}`；上面每张表都会列出，没有可做的就是 0。`blanked` 只统计仍然带有内容的行。

- **幂等。** 重复调用报告它还找到的行，什么都不剩时各处报 0，并把 `erased_at` 往前移，让错过第一次的镜像在删除流上再次收到通知。
- **顺序。** 在删除该用户的 session 或角色实例**之前**调用。场景状态、角色之间的关系和关系扫描的表只以角色实例为键，所以只有角色实例的行还在时才够得着它们。
- **抹除守得住。** `engine.user_erasures` 里有的用户就是已不在的用户。从第一次调用起，引擎不再为该用户写入观念、记忆、关系扫描、fame、存下的地方和穿着、事件剧本，以及语音 bootstrap，也不新建好感度行；两个回填（`backfill-dreaming`、`backfill-views`）都不读他留下的聊天历史。所以保留聊天历史的部署不会把抹掉的数据重新生成出来，无论回填或清扫器什么时候再跑。该用户之后发来的消息照常回复，后处理不派生任何东西，也不发起模型调用。语音轮用它在内存里拼好的 bootstrap 回复，这份 bootstrap 不会存下来。那一轮的审计行（`companion_decision_events`、场景主管的 `chat_scene_events` 行、画图与识图事件）照常写入，再调用一次抹除即可清空。那一轮写在自己消息行上的内容属于聊天历史，例如配置了 `[tasks.chat_vision]` 时对用户所发图片的描述，会[留下](#抹除留下什么)。墓碑提交时链还在跑的场景秘书和事件编剧不写行。[视频提示词路由](api-reference.zh.md#post-v2compsessionsession_idmessagemessage_idvideocompose)不为已抹除的用户启动任务（`404`），当时还在跑的任务也不会关闭它的行。
- **永久。** 没有任何路由能撤销抹除。要让某个用户回来，只能由运维方删除 `engine.user_erasures` 里他的那一行。之后他会像新用户一样被抽取：配置里有 `[tasks.view_extraction]` 时，留下的聊天历史会从头读起。
- **进行中的写入。** 已经拿到 session 锁的受保护写入会先完成，之后的删除会连它写下的一起带走。进行中的观念抽取写不回观念：只有该用户的 `user_metadata` 行上还是它的认领时，它才写入，而抹除先删这一行，再删观念。墓碑提交之后才写 bootstrap 的语音轮，什么都存不下。仍然敞开的只有一条语句的宽度：一次写入的检查恰好在墓碑提交之前开始。调用前先停掉该用户的流量可以避开它，再调用一次抹除会删掉它写下的内容；此后不会再有新的写入。
- **调用失败。** 如果一次调用在第一个事务之后失败，墓碑已经在了：再调用一次即可把抹除做完。

### 抹除留下什么

抹除不碰下列各表，其中有些带有文字。多数表靠外键清除：调用方在抹除之后删除它们所属的会话、消息或角色实例时，这些行随之删除。

| 表 | 内容 | 何时消失 |
|----|------|----------|
| `chat_sessions`（`voice_bootstrap` 键除外） | 会话及其 metadata | 调用方删除它，或删除它的角色实例 |
| `chat_session_members` | 群聊里坐着哪些成员 session：两个 session id 和 `joined_at`，没有文字 | 两个 session 中任一个被删除 |
| `chat_messages` | 聊天历史，包括回合写在消息行上的内容，例如对用户所发图片的描述 | 调用方删除它，或删除所属会话 |
| `activities` | 一次约会，含 `place` 与 `content` | 所属会话被删除 |
| `life_choices` | 她提出过什么、结果如何 | 所属会话被删除 |
| `chat_turn_queue` | 排队的一轮，请求参数在 `params` 里 | 所属会话或用户消息被删除 |
| `chat_message_reactions` | 对一条消息的表情 | 所属消息被删除 |
| `persona_instances` | 该用户的角色实例 | 调用方删除它 |
| `persona_events` | 她的生活事件，不含剧本 | 她的角色实例被删除。删除会话或消息只清空指针。 |
| `persona_instance_items` | 她的物品与衣服，含名称 | 她的角色实例被删除。删除消息只清空指针。 |
| `world_worldviews` | 用户自己写的世界观文字 | 调用方删除它。它没有外键，引擎只读取它。 |
| `llm_generations` | 每次调用的模型、用量与耗时，没有原文 | 不会消失。删除会话会清空 `session_id`。 |
| `relationship_scan_events`、`view_extraction_events` | 计数与 id | 不会消失。指向会话、消息或角色实例的指针在目标被删除时清空；`generation_id` 保留。 |
| `row_deletions` | 被删除的行的 id | 不会消失 |

## 审计

`engine.view_extraction_events` 每次抽取调用一行。

| 列 | 含义 |
|----|------|
| `run_id` | 这次运行。 |
| `kind` | `run`（轮后或闲置触发）或 `backfill`。 |
| `status` | `ok`（至少一个操作通过）、`empty`（一个都没通过）、`parse_error`（没有可用的 `ops`，或回复因长度被截断）、`failed`（调用或写入失败）。 |
| `first_message_id`、`last_message_id` | 这一批的第一行与最后一行。`ON DELETE SET NULL`。 |
| `lines` | 这一批的行数。 |
| `applied` | 通过检查的操作，按 `op` 计数。 |
| `rejected` | 被丢弃的操作，按原因计数。 |
| `evicted` | 淘汰的观念数。 |
| `generation_id` | 连到 `engine.llm_generations` 的 join key，`ON DELETE SET NULL`。没有收到响应时为 `NULL`。 |
| `created_at` | 写入时间。 |

这张表没有用户列，也没有原文，只能通过它的首尾消息，或通过所属生成记录的会话，查到是哪个用户。调用在 `llm_generations` 里记为任务 `view_extraction`：

```sql
SELECT e.created_at, e.kind, e.status, e.lines, e.applied, e.rejected, e.evicted,
       g.model, g.usage
FROM engine.view_extraction_events e
JOIN engine.chat_messages m ON m.id = e.last_message_id
JOIN engine.chat_sessions s ON s.id = m.session_id
LEFT JOIN engine.llm_generations g ON g.generation_id = e.generation_id
WHERE s.user_id = $1
ORDER BY e.created_at DESC;
```

见 [llm-audit.zh.md](llm-audit.zh.md#怎么读)。

## 配置

`[tasks.view_extraction]` 段打开抽取。**引擎对下表的任何键都没有默认值。** 有这个段时，除 `only_users` 和 `injection` 外，`filter_prompt` 和其余每个键都必填；缺少或超出范围时拒绝启动，并指出第一个有问题的键。模型、fallback、temperature、`max_tokens` 与 `timeout_secs` 的设置方式与其他任务相同（[model-config.zh.md](model-config.zh.md#任务名)）。

示例值只是起点。标为「是」的一组在一个生产部署的历史上整体回放过，其余没有这样测过。

| 键 | 示例值 | 回放过 | 含义 |
|----|--------|--------|------|
| `filter_prompt` | 见文件 | | system 消息。空白拒绝启动。 |
| `batch_lines` | `60` | 是 | 一次调用读的行数，也是触发轮后运行所需的未读行数。至少 1。 |
| `max_views` | `99` | 否 | 一个用户的列表最多有多少条观念。至少 1。 |
| `statement_max_chars` | `60` | 是 | 陈述的最大长度，按字符计。至少 1。示例 prompt 里写的是同一个数。 |
| `scenes_per_persona` | `2` | 是 | 一个角色在每一侧最多计入的场景数。至少 1。 |
| `mid_from` | `2` | 是 | 净值从多少起是 `mid`。至少 1。 |
| `high_from` | `4` | 是 | 净值从多少起可以是 `high`。不小于 `mid_from`。 |
| `high_strong_share` | `0.5` | 是 | 达到 `high` 时，强场景在支持场景中的最低占比。大于 0，至多 1。 |
| `stated_floor` | `"mid"` | 否 | 净值至少为 1、又有 `stated` 支持场景的观念的最低档位：`low`、`mid` 或 `high`。 |
| `context_chars` | `60` | 否 | 角色上一句话显示多少个字符。 |
| `idle_secs` | `86400` | 否 | 用户多少秒没有活动后，清扫器才读他。至少 1。 |
| `idle_min_lines` | `20` | 否 | 清扫器抽取所需的未读行数。至少 1，至多 `batch_lines`。 |
| `prompt_chars` | `400` | 否 | 聊天 prompt 里观念的预算，按字符计。不小于 `statement_max_chars` + 5。 |
| `only_users` | 未设置 | | 可选的用户 id 列表。只读这些用户。 |
| `injection` | 未设置 | | 可选的表：观念需要的来源，以及一行显示的概率（[model-config.zh.md](model-config.zh.md#tasksview_extractioninjection--观念按来源与概率注入opt-in)）。 |

`only_users` 只限制抽取：已经存下的观念照样进 prompt，也照样列出。拼错的键与任何未知键一样被忽略，所以 `only_users` 拼错时会读所有人，而启动时不会把解析后的设置写进日志。`eros-engine backfill-views --dry-run` 不调用模型，会打印将抽取多少用户；启动 `serve` 之前先核对这个数。

示例配置里这个段是启用的。直接使用示例配置的部署，会开始读每个用户的历史。

要停掉全部抽取，就删掉这个段。已存的观念保留，仍会列出和导出，`level` 为 `null`，不进任何 prompt。

清扫器由以下变量设置：

| 变量 | 默认 | 效果 |
|------|------|------|
| `VIEW_EXTRACTION_DISABLED` | 未设置 | `1` 或 `true` **只停清扫器**。轮后运行照常进行。 |
| `VIEW_EXTRACTION_TICK_SECS` | `300` | 两次清扫之间的秒数。`0` 同样停掉清扫器。 |
| `VIEW_EXTRACTION_BATCH` | `20` | 每次清扫的用户数，至少 1。 |

## 回填

```
eros-engine backfill-views [--user UUID]... [--dry-run] [--skip-history]
```

部署加上这个段时，已有的历史由这个子命令处理。它需要当前的 schema，配置里也要有这个段。`serve` 从不启动它，它也不读 `VIEW_EXTRACTION_DISABLED`。

| 命令 | 做什么 | 模型调用 |
|------|--------|----------|
| `backfill-views --dry-run` | 打印总数：`users: N; unread lines: N; calls: N (at most N for one user)`。 | 无 |
| `backfill-views` | 逐个用户一批一批地读，直到剩下的不足一批；调用次数不超过开始时的计划。 | **付费**，每批一次 |
| `backfill-views --skip-history` | 把游标移到当前时间，什么都不读。打的行只读之后的；[按钮习惯](#按钮习惯)有自己的时间窗，不受游标影响。 | 无 |
| `backfill-views --skip-history --dry-run` | 打印会移动多少用户的游标。 | 无 |

- 如果不想读历史，要在带着这个段启动 `serve` 之前先运行 `--skip-history`。
- `--dry-run` 与 `--skip-history` 不需要 API key。
- `--user` 把运行限定在指定的用户，可以重复给出。不在 `only_users` 里的会在 stderr 上点名并略过。
- 它与在线抽取使用同一种认领。正在被抽取的用户留给下一次运行；某一批失败时，这个用户到此为止，也留给下一次运行。
- 未知的参数，或配置里没有这个段，以状态码 2 退出。

## 已知限制

- **观念会跨角色。** 用户在一个角色面前表现出来的，会影响其他角色怎么对待他，只受 `memory_scope` 与亲密度的门控，以及部署设定的[观念需要的来源](#聊天-prompt)限制。用户本人的列表会显示每条观念来自哪些角色。
- **观念里能写什么，取决于部署的 prompt。** 示例 prompt 要求不写职业、学历、家庭、住处、财产，也不从这些推断观念。引擎不检查陈述的内容。
- 观念可能是错的。引擎数的是同一种解读出现了多少次，不判断它是否属实。
- 连续第三次失败会让游标越过一批，这些行不再重试。
- `duplicate` 只比较一模一样的句子。同一条观念换一种说法会成为第二条，除非模型用 `support` 支持原来那条，或把两条合并。
- 归档一段关系后，从中读出的句子留在列表里。解散一个群后，连证据也留着。
- 证据减少或规则改变之后，导出的 `level` 会滞后，直到镜像从头重新遍历。
- 一次触发只运行一次，所以不做回填时，很长的历史追得很慢。
- 语音通话一直使用第一轮冻结的观念，直到通话结束。删除观念影响不到正在进行的通话。
- 删除之前打的、还没读过的行，可能让已删除的观念回来。

## 源码

- `crates/eros-engine-core/src/views.rs` —— 词表、`confidence`、`check`
- `crates/eros-engine-core/src/scope.rs` —— `memory_scope` 与亲密度门控
- `crates/eros-engine-core/src/chance.rs` —— 一行显示的概率
- `crates/eros-engine-store/src/user_view.rs` —— `UserViewRepo`：行、认领、游标、写入、读取
- `crates/eros-engine-store/src/session_archive.rs` —— 归档怎样处理证据
- `crates/eros-engine-store/src/erasure.rs` —— `erase_user`、删除与清空的表清单、用户抹除流
- `crates/eros-engine-store/src/row_deletion.rs` —— `engine.row_deletions`、行删除流
- `crates/eros-engine-llm/src/model_config.rs` —— `ViewSettings`、这个段的启动检查
- `crates/eros-engine-server/src/pipeline/view_extraction.rs` —— 一次运行、轮后触发、清扫器
- `crates/eros-engine-server/src/pipeline/press_habits.rs` —— 计数的动作、时间窗与门槛
- `crates/eros-engine-server/src/view_context.rs` —— 聊天 prompt 里的行、预算、来源与掷骰
- `crates/eros-engine-server/src/pipeline/voice.rs` —— 语音 bootstrap
- `crates/eros-engine-server/src/routes/user_rows.rs` —— 用户本人的列表与删除
- `crates/eros-engine-server/src/routes/svc.rs` —— `/svc/v1/*` 各子树
- `crates/eros-engine-server/src/backfill.rs` —— `backfill-views`
- `crates/eros-engine-store/src/chat.rs` —— `set_voice_bootstrap`、`action_presses`
- `crates/eros-engine-store/migrations/0000_baseline.sql`：`user_views`、`view_extraction_events` 与 `user_metadata` 的 `views_*` 各列；`0111_user_bio.sql`：小传的各列
- `examples/model_config.d/views.toml` —— `[tasks.view_extraction]`
- 设计：[2026-12-24-insight-3-0-views-design.md](superpowers/specs/2026-12-24-insight-3-0-views-design.md)；观念需要的来源与掷骰：[2026-12-26-injection-by-chance-and-view-sources-design.md](superpowers/specs/2026-12-26-injection-by-chance-and-view-sources-design.md)；prompt 里各行的顺序，以及列表满时怎么腾位置：[2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md](superpowers/specs/2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md)
