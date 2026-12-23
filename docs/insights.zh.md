# 洞察

[English](insights.md) · [中文](insights.zh.md)

洞察流水线从对话里建立引擎对真人用户的了解，分两层。**事实账本**（`engine.human_facts`）记录抽取调用从每一轮挖出的原子事实，每条不同的事实一行，附复现计数器；**事实分组**把换了说法、讲的是同一件事的行归到一起。**画像**（`engine.human_insights`，每个用户一行）按计划从账本派生，不是逐轮更新；聊天 prompt、语音开场、画像端点和画像导出都读它。每次 LLM 调用都在 `engine.human_insights_events` 留一行审计。用户本人可以逐条删除事实、事实分组或抽取出的记忆，用户的数据也可以一次调用抹除，导出会把这两种删除都传达给下游镜像。

按关系分开的 `character_insights` 与 `user_insights` 两条链是另外的流水线，各有自己的表，见 [llm-audit.zh.md](llm-audit.zh.md#角色画像与用户画像实验特性)。从 v2.3.1 或更早版本升级的部署，升级步骤见 [migrating/v2-4-0-insights-2-0.md](migrating/v2-4-0-insights-2-0.md) 与 [migrating/v2-4-1-insights-cleanup.md](migrating/v2-4-1-insights-cleanup.md)（仅英文）。

```
用户消息 + 助手消息
   │
   ├─ insight_extraction   system = filter_prompt（部署自有）
   │   → {"facts": [{content, category, domain, …}]}      审计行  stage='facts'
   │
   ├─ 账本写入             engine.human_facts   （精确匹配去重，复现计数）
   │   ├─ pending_facts += N      engine.human_profile_state
   │   └─ 事实分组清扫器（默认每分钟）：给新行算向量，放进它所复述的
   │        那条更早事实的组                                     group_id
   │
   └─ pending_facts ≥ 20，或闲置满闲置时长（清扫器；默认一小时）
        └─ profile_rebuild   两次调用：选出的现实事实，以及与 kinks 有关的事实
            → 整行替换 engine.human_insights         审计行  stage='profile'
```

## 事实账本

`engine.human_facts` 每个用户的每条不同事实占一行。账本只记录，不裁决：「用户单身」和之后的「用户有伴侣」是两行，各带自己的时间戳。判断当前什么为真，是派生画像和下游消费方的事。

| 列 | 含义 |
|----|------|
| `id` | 行 id。 |
| `user_id` | 谁的事实。无外键。 |
| `content` | 事实的一句话表述，保持首次出现时的写法。 |
| `category`、`domain`、`evidence_type`、`temporality`、`persistence`、`confidence` | 首次出现的六个标签；复现不会重新打标签。词表见[下文](#词表)。 |
| `occurrences` | 输出过这条事实的抽取运行次数。 |
| `session_count` | 见过它的 session 数（计数规则见下）。 |
| `first_seen_at`、`last_seen_at` | 首次与最近一次出现的时间。 |
| `first_session_id`、`first_message_id`、`last_session_id`、`last_message_id` | 首次与最近一次出现的来源。外键，`ON DELETE SET NULL`。 |
| `first_run_id`、`last_run_id` | 抽取运行的关联 id（即审计行的 `run_id`）。不是引用。 |
| `roleplay`、`content_hash` | 生成列：`evidence_type = 'roleplay_expression'`，以及 `md5(engine.fact_norm(content))`。 |
| `group_id` | 该行所属的[事实分组](#事实分组)。每行起初自成一组。没有外键：共用同一个 id 的行就是一组。 |
| `embedding` | 该事实的向量，事实分组清扫器放置这一行之前为 `NULL`。 |

**去重。** 用户、证据类别和归一化后的文本三者相同才算同一条事实：在 `(user_id, roleplay, content_hash)` 上建唯一索引。`engine.fact_norm` 做 NFKC、转小写、去掉空白与标点（ASCII 和常见的 CJK 符号）。去重只做精确匹配，不做 embedding 或改写合并，所以否定、含糊、带条件或换了说法的变体各占一行。`roleplay_expression` 事实绝不与其他证据类型合并。换了说法的行改由[事实分组](#事实分组)归到一组，不合并任何一行。

**一次出现 = 一次输出过该事实的抽取运行。** 1:1 一轮产出多条助手消息，每条消息各跑一次；群聊每轮跑一次。同一次运行的数组里的重复项只算一次，先出现的那条胜出。

**命中去重时**，该行保留原文本与标签，`occurrences` 加一；`last_seen_at` 与 `last_*` 指针移到新的运行上；只有新运行的 session 与已存的 `last_session_id` 不同时，`session_count` 才加一。这个近似在事实于两个 session 之间交替出现时会多计，但能精确判断「是否在两个及以上 session 出现过」，而档位只需要这一点。

**复现档位**由计数器派生，导出时作为 `recurrence`：

| 档位 | 条件 |
|------|------|
| `once` | `occurrences = 1` |
| `repeated_in_session` | `occurrences > 1` 且 `session_count = 1` |
| `repeated_across_sessions` | `session_count > 1` |

档位与 `persistence` 标签并用，不取代它：`persistence` 能区分「此刻在地铁上」和长期特质，计数器做不到。

## 事实分组

事实分组是同一个用户账本里换了说法、讲的是同一件事的那些行：「用户喜欢爬山」和「用户很喜欢爬山」是同一组里的两行。行从不合并也不改写；分组只是这些行之上的一个视图，让用户按「一件事」而不是按「一种说法」来查看和删除引擎对自己的了解。真实事实和角色扮演表达从不同组。

**放置。** 新行起初自成一组，没有向量。`serve` 里的一个清扫器负责放置：每隔 `FACT_GROUPING_TICK_SECS`（默认 60 秒）取最旧的未放置行，每批 `FACT_GROUPING_BATCH` 行（默认 500），用[写入用的 embedding 模型](model-config.zh.md)一次调用算出向量，再逐行放置：

- 每组的**首条事实**是组里最早的那一行。在同一用户、同一证据类别（是否角色扮演）的已放置行里，清扫器找出离新行最近的首条事实。
- 两者的余弦相似度不低于 `FACT_GROUPING_THRESHOLD` 时，新行加入那一组；否则自成一组，并成为这一组的首条事实。
- 新行只跟首条事实比，从不跟组里后来的成员比，所以一组不会顺着一串近邻越长越大：每个成员与本组首条事实的相似度都达到阈值。

一批满了就立刻开始下一批，积压几分钟就能消化；某一批里有放置失败，或者一行都没放成，就等下一个 tick。放置失败还会让同一用户在这批里更晚的行也等到那时，所以每个用户的行总是从旧到新放置。分组上线时账本里已有的行，走的也是同一个队列。

**阈值。** 默认 `0.96`，是对引擎默认写入模型 voyage-4-lite 实测得到的门槛。在一个生产部署的账本上实测，voyage-4-large 在 `0.94` 达到同样的质量：两位独立判官都认定是重复的每一对，它都归到了一组；而它归到一起的配对里，约九分之一相差一个细节（一方多说了点什么），也没有任何阈值能把这类配对和真正的同义改写分开。voyage-4-large 用 `0.96` 时，这类配对少一半，但约每二十对重复会漏掉一对。其他模型没有实测。

**一组显示什么。** 代表文本是出现次数最多的成员，并列时取最早的。`occurrences` 与 `session_count` 是成员之和，所以同时见到两个成员的一次运行或一个 session 会算两次；`recurrence` 由这两个和派生；`first_seen_at` 取最早成员的，`last_seen_at` 取最晚成员的。

**谁用分组。** 只有用户本人的[分组路由](#逐条删除事实或记忆)，以及用户本人事实列表上的 `group_id`。派生画像读的是行；事实导出不带 `group_id`（一行在导出流里首次出现之后才被放置，而放置不会推进 `last_seen_at`）；抹除照旧连同向量一起删除行。

## 事实抽取

`[tasks.insight_extraction]` 提供模型、fallback、temperature、`max_tokens` 和采样参数。它的 `filter_prompt` 是 system 消息，归部署所有；引擎没有内置的抽取 prompt。用户消息由 `prompt::facts_user_message` 构造：

```
用户: {user message}
AI:   {assistant message}
```

### 何时运行

它属于 post-process，在回复之后 spawn，从不阻塞回复。`memory_scope` 只管 prompt 注入，不管抽取。

- **1:1 文本轮**（`post_process::run`）：每条非空文本的助手消息各跑一次，把用户消息与该条消息的文本配对。用户这一轮带 action 时，用户文本前会加上 action 标记。**纯按钮回合**不跑抽取：这一轮带 action、用户没有打字、action 里也没有用户自己写的字（`custom` 或 `custom_together` 的文字、手写的 `name`、`gift` 的名字、`date` 的地点与内容）。这种回合的用户一行只是引擎自己拼的标记，说不出关于用户的任何事。这一轮的其他读者（记忆写入、亲密度评估、场景秘书）照旧读带标记的文本。
- **群聊轮**（`post_process::run_group`）：每轮跑一次。助手一侧是所有非空回复，写成 `{speaker name}：{reply}` 的行。见 [group-chat.zh.md](group-chat.zh.md#进入-11-的内容)。
- **语音轮**从不运行。
- session 已归档或用户文本为空白时，这次运行被跳过。

### 输出契约

回复是一个 JSON 对象，其中 `facts` 是对象数组：`content` 加六个标签。自带的 `examples/model_config.toml` prompt 给出了确切形状，并要求至多 12 条、没有新内容时输出 `{"facts":[]}`、只写关于真人用户的事实（不写 AI 的台词或人设）、角色扮演表达标为 `roleplay_expression`、不写任何地理信息和第三方姓名。

引擎对回复做的处理：

- 按 JSON 解析，先解析整段文本，再解析第一个平衡的 `{…}` 块。解析不出 JSON，这次运行结束（审计状态 `parse_error`）。
- 把 `facts` 当数组读，保留是对象、且 `content` 既非空白也非占位串（`string`、`null`、`unknown`、`n/a`、`未知`、`无`，或 `<…>` / `「<…>」` 形状的槽位）的项。其余任何项都被忽略，只要忽略了任何一项，这次运行就记录一条带数量的警告。仍停留在字符串数组契约的 prompt 因此不会往账本写任何东西，并且每次运行都告警。
- 把标签收敛进下面的词表；缺失或不在词表里的标签从不拒绝一条事实。
- 没有可用事实时结束这次运行（审计状态 `empty`）。
- 用一条语句把可用事实写入账本，所以写入失败不改变任何东西，重试也不会把同一条事实计两次。

### 词表

词表归引擎所有，每个标签都对照它校验。`content` 会 trim；`content` 为空白或占位串的项被跳过。

| 字段 | 取值 | 兜底 |
|------|------|------|
| `evidence_type` | `explicit_statement`、`explicit_agreement`、`observed_behavior`、`roleplay_expression`、`legacy_profile`、`unknown` | `unknown` |
| `category` | `fact`、`preference`、`aversion`、`goal`、`value`、`habit`、`skill`、`event`、`emotion`、`relation`、`communication_style`、`roleplay_tendency`、`constraint`、`other` | `other` |
| `domain` | `basic_profile`、`career`、`education`、`technology`、`finance`、`family`、`friendship`、`romance`、`sexuality`、`kink`、`health`、`mental_health`、`lifestyle`、`hobby`、`ideology`、`personality`、`communication`、`other` | `other` |
| `temporality` | `atemporal`、`current`、`past`、`future`、`unknown` | `unknown` |
| `persistence` | `stable`、`ongoing`、`transient`、`one_off`、`unknown` | `unknown` |
| `confidence` | `high`、`medium`、`low`、`unknown` | `unknown` |

`domain` 里出现的 `politics` 和 `religion` 映射到 `ideology`；其他不在词表里的值（包括 `location_culture`）都变成 `other`。`legacy_profile` 标记升级时由 2.0 之前的画像值播种出的事实，示例 prompt 不会提供它。prompt 用了比这些列表更丰富的词表的部署，会把多出来的粒度损失成 `other` 和 `unknown`；这是设计如此，不是错误。

## 派生画像

`engine.human_insights` 每个用户一行，以 `user_id` 为键（无外键）。画像对用户是全局的：事实来自用户聊过的每一个角色，没有任何一列记录哪个角色听到了什么。只有重建会写它，别的都不写。

| 列 | 类型 | 含义 |
|----|------|------|
| `occupation` | `TEXT` | 职业与工作状态，含行业、职级或日常细节。 |
| `mbti_guess` | `TEXT` | 自报的类型原样填；否则是谨慎的推测，措辞上带推测语气，依据是账本里反复出现的模式。 |
| `love_values` | `TEXT` | 对恋爱关系的态度与期待；至多三条命题。 |
| `emotional_needs` | `TEXT` | 需要什么样的情感支持；至多三条命题。 |
| `life_rhythm` | `TEXT` | 作息与日常节奏的具体模式。 |
| `interests` | `TEXT[]` | 兴趣爱好；每项是带实际细节的具体短语。 |
| `personality_traits` | `TEXT[]` | 性格特质；每项是有情境依据的具体短语。 |
| `deal_breakers` | `TEXT[]` | 现实生活中无法接受的点；对 AI 说话风格的不满、剧情里的即时反应不算。 |
| `education` | `TEXT` | 学校、专业、在读或已毕业。 |
| `education_level` | `TEXT` | `secondary_or_below`、`associate`、`bachelor`、`master`、`doctorate` 之一。 |
| `education_status` | `TEXT` | `enrolled` 或 `graduated`。 |
| `family` | `TEXT` | 家庭结构：婚育状况、成员、关系。 |
| `relationship_history` | `TEXT` | 过往感情：上一段怎么结束、单身多久。 |
| `social_pattern` | `TEXT` | 独处或聚会的倾向、线上线下的习惯。 |
| `future_plans` | `TEXT` | 近期目标与人生方向。 |
| `finance_status` | `TEXT` | 收入线索与消费习惯；仅在用户说过时才写。 |
| `kinks` | `TEXT[]` | 具体的玩法与角色设定；来自角色扮演的项在短语里写明。 |
| `ideology` | `TEXT` | 政治、宗教与社会价值立场；依据行为推断时措辞留有余地，绝不依据用户是谁。 |
| `mental_health` | `TEXT` | 仅限用户自述，不做诊断。 |

共 19 个字段（`education_level` 与 `education_status` 算两个），外加 `user_id` 和 `updated_at`。未知即缺省：空字段是 `NULL`（或 `[]`），从不存占位值。该行没有地理、性别偏好和年龄范围的列（`city`、`location`、`hometown`、`nationality`、`preferred_gender`、`age_min`、`age_max`）；需要它们来做匹配的部署，应直接向用户收集。

索引：`interests` 和 `personality_traits` 上的 GIN，以及 `(updated_at, user_id)` 上的 btree（导出的 keyset）。启用行级安全且不设 policy，`anon` 与 `authenticated` 角色（存在时）被撤销权限。

### 状态与触发

`engine.human_profile_state` 为每个有事实的用户保留一行：

| 列 | 含义 |
|----|------|
| `pending_facts` | 自上次落定的重建以来写入或累加的账本事实数。 |
| `last_fact_at` | 计数器上次变动的时间（或失败上次把它往后推的时间）。 |
| `last_rebuilt_at` | 上次重建落定的时间。 |
| `rebuild_failures` | 连续失败的重建次数。 |
| `claimed_at` | 重建进行中时设置；它的值就是这次认领的令牌。 |
| `rebuild_due` | 由删除事实设置：清扫器下一个 tick 就重建这个用户。 |

每次抽取运行写入或累加了 N ≥ 1 条账本行之后，`pending_facts` 增加 N，`last_fact_at` 设为当前时间。重建有两种启动方式：

- **计数。** 一次运行之后 `pending_facts` 达到 20，该运行的 post-process 任务就地重建。它本来就在回复路径之外。
- **清扫。** 清扫器每隔 `PROFILE_REBUILD_TICK_SECS` 醒来，认领至多 `PROFILE_REBUILD_BATCH` 个 `pending_facts > 0` 的用户，条件是已闲置（`last_fact_at` 早于 `PROFILE_REBUILD_IDLE_SECS`）或因[删除事实](#逐条删除事实或记忆)而到期。到期的用户优先，其次是等得最久的，然后逐个重建。清扫器关闭时，只有计数触发，到期的用户也要等它。

重建先认领状态行，所以重叠的轮次与清扫器不会把同一个用户重建两次。超过 600 秒的认领被视为已死亡的 worker 留下的，可以被再次认领；清扫器在每个用户重建前刷新其认领，所以一个长批次不会把自己批尾的认领拖到可被再次认领。认领是令牌：只有 `claimed_at` 仍是这次认领写下的值时，重建才会写画像、落定状态行。认领已被释放（删除事实会释放它）或被别人接手的重建，什么都不写，也不落定。

### 重建读什么

只读该用户的账本，别的什么都不读：**绝不读上一版画像。** 改写旧画像会让输出膨胀、被截断，而账本已经包含画像所概括的一切。

**一个事实组一行。** 账本按[事实分组](#事实分组)来读。一组渲染成一行：代表事实的原文与证据类型（`occurrences` 最多的成员，并列取最早的），组内最强的 `persistence`（`stable` > `ongoing` > `unknown` > `transient` > `one_off`，`unknown` 时省略），按成员求和的复现档位与计数，最近一次出现的日期，组内多于一条事实时附成员数：

```
## hobby
- 爱爬山（证据: explicit_statement；持续性: stable；复现: repeated_across_sessions，×5，4 个会话；最近 2026-10-25；组内 3 条）
```

标签按原样的代码打印，因为 prompt 的规则里引用的就是这些代码。各行列在 `## <domain>` 标题下，domain 取代表事实的。

**两次调用，各有各的输入。** 事实是 `roleplay_expression` 的组是剧情组，其余是现实组；一个组不会两者混装。

| 调用 | 读什么 | 预算 | 写什么 |
|------|--------|------|--------|
| 现实 | 现实组。 | 16,000 个字符 | `kinks` 以外的所有字段。 |
| kinks | 两块：`kink` 与 `sexuality` 域的现实组（用户说过或做过的），以及剧情组。有可数的东西时还有第三块：[按钮次数](#按钮次数)。 | 4,000 与 8,000 个字符，两块各算各的 | `kinks`。 |

`kink` 或 `sexuality` 域的现实组两次调用都读得到。剧情组绝不会出现在现实调用的输入里。

**选材。** 每份输入按顺序放入，直到文本（含标题）达到预算。放不下的组跳过，继续看下一组。

- *现实调用：* 先 `stable` 组，再 `ongoing` 组（会话数多的在前，其次是最近的）。然后是保底：`other` 以外的每个 domain，按字母序、各 domain 轮流一次一个名额，补到三组，候选是该 domain 的 `unknown` 组与在不止一个会话里出现过的 `transient` / `one_off` 组。之后是其余的 `unknown`，最后是 `transient` 与 `one_off`，都按会话数、出现次数、新近度排。
- *kinks 调用的现实块：* `stable`、`ongoing`、`unknown`，再是 `transient` / `one_off`；每档之内按会话数、出现次数、新近度。
- *kinks 调用的剧情块：* 按会话数、出现次数、新近度。

没放进去的组留在账本里，只是不进这一次重建。某份输入有组没放进去时，它的 prompt 会说明这是选出的一部分，不是整本账本。

**发起哪几次调用。** 一次调用要读的事实里有一条撑得起字段（不是从未跨会话复现的 `transient` 事实），并且预算里放得下东西，才会发起。只有现实事实的账本发起一次调用；只有剧情的账本也是一次。只要账本里有任何一条事实，一个数出来的习惯就足以发起 kinks 调用；账本为空时画像直接清空，什么都不数。

#### 按钮次数

[纯按钮回合](#何时运行)不跑抽取，单独一次点击也说明不了什么。反复按才说明问题，所以引擎在重建时从 `engine.chat_messages` 现数，kinks 调用读到的是措辞固定的一行：

```
- 和 AI 舌吻：提出 12 次，分 5 天；AI 答应 9 次，没答应 3 次；没答应后在同一会话里又提出 2 次；最近 2026-12-20
```

- **数哪些：** 需要性向相容才会被接受的动作：`touch`、`lick`、`french_kiss`、`tease`、`ask_massage`、`strip`、`ask_strip`、`lingerie` 与 `sexy_pajamas` 两种 `ask_wear`、`sex_together`（另写明其中多少次要求不戴套）、`body_wash_together` 与 `hot_tub_together`。日常动作和天然组的其他动作不数。
- **算习惯的门槛：** 最近 60 天里同一种动作至少 5 次，并且分布在至少 2 个不同的日子（按 UTC）。用户的所有会话一起算，有没有同时打字都算。
- 「又提出」数的是：没被答应、而且用户之后在同一会话里又按了同一种动作的那些点击。
- 一次点击是一次请求。这一行把答应的和没答应的分开写；prompt 也写明，提出不等于发生过，用户亲口说的优先。
- 现实调用从不读它。不存任何东西：没有表，也没有接口。点击不推动计数器，所以不会引发重建。

### 重建写什么

每次调用按自己的 schema 返回一个 JSON 对象（schema 只用 `<…>` 占位符，绝不放可能被照抄回来的示例值）：现实 schema 列出 `kinks` 以外的所有字段，kinks schema 只列 `kinks`。prompt 带的规则：

- 只填所列事实清楚支持的字段，其余省略。
- 数组字段每个至多 12 项，按出现频次与新近度挑选，不得重复，原样重复或换措辞重复都不行。
- `transient` 事实不进任何字段，除非跨会话复现。
- `kinks` 里证据为 `roleplay_expression` 的条目，在短语里写明「角色扮演中」；用户说出口的偏好照原样写。
- `mental_health` 只记用户自述；`ideology` 可以依据事实里呈现的行为，措辞留有余地。
- `education_level` 是对象 `{"level", "status"}`；没有可写内容时输出 `{}`。
- 回复是一个紧凑的 JSON 对象，不缩进、不换行。

写入之前，引擎把每个对象投影到各列，并丢掉不携带信息的值：标量必须是 JSON 字符串；数组只保留字符串项——每项只留第一次出现，至多 12 项（`PROFILE_LIST_MAX_ITEMS`），所以无视上限或在同一批上打转的回复写出的行仍然有界——空白、`string`、`null`、`unknown`、`N/A`（不分大小写）、`未知`、`无`，或没填的 `<…>` / `「<…>」` 占位符都被丢弃。`education_level.level` 与 `.status` 各自只在属于上表代码之一时保留。类型不对的值与未知的键都被忽略。

**一个回复只写自己那一半**，不管模型返回了什么：现实调用回复里的 `kinks` 被丢掉，kinks 调用的回复只读 `kinks`。所以剧情证据进不了现实字段：它不在现实调用的输入里，而读得到它的那次调用只能写一个字段。现实那一半还留着一道看账本的闸：账本没有 `health` 或 `mental_health` 域的现实事实时，丢弃 `mental_health`。

**两半各写各的。** 画像行分两半，`kinks` 以外的所有字段与 `kinks`，在认领之下由一条语句写入：

| 这次调用 | 它那一半 |
|----------|----------|
| 没有发起 | 清空。 |
| 回复里有可写内容 | 整半替换：回复里省略的字段变空。 |
| 回复是对象但没有可写内容（包括 `{}`） | 清空。 |
| 没有回复，或回复不是 JSON 对象 | 保留库里的值。 |

只要写了这一行，`updated_at` 就会移动，这正是该行出现在 `GET /svc/v1/insights/changes` 里的原因。

### 结果

| 结果 | 何时 | 画像行 | 计数器 |
|------|------|--------|--------|
| `ok` | 没有调用失败，且至少一半被替换。 | 每一半照上表。 | `pending_facts = 0`，`last_rebuilt_at = now`，`rebuild_failures = 0`。 |
| `empty` | 用户没有账本行，或没有该发起的调用（只有从未跨会话复现的 `transient` 事实，也没有[数出来的习惯](#按钮次数)），或每个回复都没有可写内容。前两种情况不发起调用：正确的回复必然是 `{}`。 | 用户有画像行时清空：每个字段为 `null` 或 `[]`，`updated_at` 前移。没有画像行的用户仍然没有。 | 与 `ok` 一样落定：这批事实作为残余被接受，用户的下一批事实重新武装触发器。 |
| `failed` | 账本或按钮次数读取失败、某次调用没有回复或回复不是 JSON 对象，或写入失败。 | 失败那次调用的那一半不动，继续服务；另一半照它自己那次调用的结果写入。 | 保留 `pending_facts`，并设 `last_fact_at = now`，于是下一次尝试再等一个完整的闲置时长（`PROFILE_REBUILD_IDLE_SECS`，默认一小时），到期的用户也一样；`rebuild_failures` 加一。重试时两次调用都重跑。第三次连续失败则改为把 `pending_facts`、`rebuild_failures` 与 `rebuild_due` 清零；若这次重建是删除之后到期的那次，先像 `empty` 一样清空画像。 |

一半会被清空，是因为同一份账本总是得出同一个答案：账本已不再支持的画像，否则会一直留着服务。清空而不删除这一行，是为了让 `GET /svc/v1/insights/changes` 把清空后的画像带给镜像。因此模型对一份丰富的账本回了 `{}` 时，那一半会空到下一次重建为止。

所以账本无法重建的用户，每一波活动至多花三次重建（每次至多两次调用），绝不会每个 tick 一次。无论哪种结果，认领都会释放。

## 读取方

### 聊天 prompt

回复 handler 读取该行，用 `human_insights_to_bullets` 渲染，标签为 `基础画像`，作为 `[user_profile]` 段的第一组，排在记忆类别分组之前。渲染多少取决于请求的 `memory_scope`，经 `InsightMode` 映射：

| `memory_scope` | `InsightMode` |
|----------------|---------------|
| `full` | Full |
| `neutral_and_relationship`（默认） | Neutral |
| `relationship_only` | Off |
| `neutral_only` | Neutral |
| `insights_only` | Full |
| `none` | Off |

Off 什么都不读。渲染器只对非空白的值输出 bullet：

| 档位 | 字段（标签） |
|------|--------------|
| Neutral 与 Full | `occupation`（`职业`）、`education`（`教育`）、`education_level` 加 `education_status`（`学历`，如 `学历：本科·在读`）、`mbti_guess`（`MBTI`）、`ideology`（`意识形态`）、`life_rhythm`（`作息`）、`social_pattern`（`社交模式`）、`personality_traits`（`性格特质`）、`future_plans`（`未来计划`） |
| 仅 Full（私密字段） | `love_values`（`感情观`）、`relationship_history`（`感情经历`）、`interests`（`兴趣`）、`emotional_needs`（`情感需求`）、`family`（`家庭`）、`finance_status`（`经济状况`）、`kinks`（`性癖`）、`mental_health`（`心理健康`） |
| 从不渲染 | `deal_breakers` |

一条 bullet 是 `{label}：{value}`，数组值用 `、` 连接。顺序固定：`职业`、`教育`、`学历`、`MBTI`、`意识形态`，然后是仅 Full 的字段（按上表顺序），再是 `作息`、`社交模式`、`性格特质`、`未来计划`。读取失败只记日志，不产生 bullet。见 [memory-layers.zh.md](memory-layers.zh.md#检索与注入)。

**亲密度门控。** 在 Full 下，每个私密字段还要过这段关系的亲密度：它只看一条线，并且要到这条线的某一档才渲染（档位是时间衰减后亲密度的 1–5 档，见 [affinity-model.zh.md](affinity-model.zh.md)；没有亲密度记录的组合两条线都按第 1 档算）。另一条线再高也解不开它，所以刷友情刷不出恋爱那一侧的字段。

| 字段（标签） | 线 | 起始档 |
|--------------|----|--------|
| `love_values`（`感情观`） | chemistry | 2（flirtation） |
| `relationship_history`（`感情经历`） | chemistry | 3（crush） |
| `kinks`（`性癖`） | chemistry | 4（lover） |
| `interests`（`兴趣`） | bond | 2（friend） |
| `emotional_needs`（`情感需求`） | bond | 3（close_friend） |
| `family`（`家庭`） | bond | 3（close_friend） |
| `finance_status`（`经济状况`） | bond | 4（confidant） |
| `mental_health`（`心理健康`） | bond | 4（confidant） |

门控按渲染后 bullet 开头的 `{label}：` 过滤，而且只做减法：中性字段从不受门控，`memory_scope` 之外的东西也不会被加进来。画像层记忆按 domain 路由用的是同一张表（[memory-layers.zh.md](memory-layers.zh.md#亲密度门控)）。

### 语音

语音 session 首轮，引导快照用同一个函数渲染同样的 bullet，放在 `[关于他]` 下。档位取自首轮的 `memory_scope`（省略时为 Neutral），快照冻结进 `chat_sessions.metadata.voice_bootstrap`，所以之后该行的变化不会进入这通通话。每一轮都用当轮的档位让冻结的 bullet 过一遍上面的亲密度门控：存下来的快照不变，进 prompt 的内容跟着这对组合的亲密度走。读取失败不会被吞掉：快照不冻结，下一轮重试。见 [memory-layers.zh.md](memory-layers.zh.md#语音轮次)。

### 画像端点

`GET /comp/user/{user_id}/profile` 把该行作为 `ProfileResponse` 返回：`user_id`、19 个字段（全部，包括三个敏感字段，因为这是用户自己的数据）和 `updated_at`。路径里的 `user_id` 必须等于 JWT 的用户（否则 403）。没有该行的用户得到 200，`updated_at: null`，标量为 `null`，数组为 `[]`。见 [api-reference.zh.md](api-reference.zh.md#get-compuseruser_idprofile)。

### 每日快照

`pipeline::snapshot::sweeper` 按 cron 计划运行（默认 `Asia/Singapore` 的 23:00），为每个 `human_insights` 行向 `engine.human_insights_snapshot` 插入一行，内容是整行的 JSONB，同一次触发的所有行共用一个 `captured_at`。没有 LLM 调用、不去重、不过滤。由 `SNAPSHOT_DISABLED`、`SNAPSHOT_CRON`、`SNAPSHOT_TZ` 配置；见 [deploying.zh.md](deploying.zh.md#運維注意事項)。

## 导出与删除

`/svc/v1/*` 下的四棵子树，每棵只在自己的 secret 设置后才挂载，所以消费方只持有它所调用的路由对应的凭据。准入用常量时间比较请求头与 secret；缺失或错误是 403，且先于查询串校验。secret 未设置的子树，响应与任何未知路径一致（既不是 403，也不是 200）。secret 会 trim，空白视为未设置，少于 32 字节则拒绝启动。

| Secret | 请求头 | 路由 |
|--------|--------|------|
| `INSIGHTS_EXPORT_SECRET` | `x-insights-export-secret` | `GET /svc/v1/insights/changes`、`GET /svc/v1/memories/changes`、`GET /svc/v1/insights/deletions` |
| `FACTS_EXPORT_SECRET` | `x-facts-export-secret` | `GET /svc/v1/facts/changes`、`GET /svc/v1/facts/deletions` |
| 以上两者任一 | 任一对应请求头 | `GET /svc/v1/rows/deletions` |
| `USER_ERASE_SECRET` | `x-user-erase-secret` | `POST /svc/v1/users/{user_id}/erase` |
| `GENOME_WRITE_SECRET` | `x-genome-write-secret` | `POST /svc/v1/genomes`、`PUT /svc/v1/genomes/{id}`（[API 参考](api-reference.zh.md#post-svcv1genomes)） |

genome 写入子树创建、覆盖角色 genome，不导出任何东西；本节其余部分讲的是另外三棵。

`rows/deletions` 只带 id，所以两个读取 secret 任一都能打开它。两者至少设置一个时挂载，每个请求头只与它自己的 secret 比较。

所有流都用 keyset 分页：`since`、一个平局 id 和 `limit`（默认 500，夹在 1..=1000）；`next` 仅在页满时出现，`null` 表示遍历结束。请求与响应形状及轮询建议见 [api-reference.zh.md](api-reference.zh.md#服務端點)。

- **画像导出。** `GET /svc/v1/insights/changes` 按 `(updated_at, user_id)` 遍历 `human_insights`。一行包含 `user_id`、`updated_at` 和除 `kinks`、`ideology`、`mental_health` 之外的每个画像字段：**这三个字段从不导出。**
- **事实导出。** `GET /svc/v1/facts/changes` 按 `(last_seen_at, id)` 遍历账本。一行包含 `id`、`user_id`、`content`、六个标签、`occurrences`、`session_count`、`recurrence`、`first_seen_at` 和 `last_seen_at`；session、消息和 run 的指针留在引擎内部。一次复现会移动 `last_seen_at`，所以每当计数器变化，该行就会在流里再出现一次。`first_seen_at` 与 `last_seen_at` 由写账本的那条语句自己打上（`now()`，复现时 `last_seen_at` 只进不退），时间戳只比提交早一条短语句，所以续接的轮询方重叠几秒即可。
- **记忆导出。** `GET /svc/v1/memories/changes` 按 `(created_at, id)` 遍历抽取出的画像层记忆。
- **用户抹除。** `GET /svc/v1/insights/deletions` 与 `GET /svc/v1/facts/deletions` 是同一条流，每个 secret 一条路由：来自 `engine.user_erasures` 的用户级墓碑 `{user_id, erased_at}`，按 `(erased_at, user_id)` keyset 分页。镜像读到一个用户，就删掉它为该用户保存的一切。
- **行删除。** `GET /svc/v1/rows/deletions` 按 `(deleted_at, id)` 遍历 `engine.row_deletions`：用户本人[删除](#逐条删除事实或记忆)的每条记忆（`kind: memory`）或事实（`kind: fact`）各有一条墓碑 `{kind, id, deleted_at}`。镜像删掉该 id 的行并记住这个 id，这样删除之前取到、却晚于墓碑到达的 changes 页不会把这行带回来。

**镜像画像、记忆或事实的消费方必须遵守这两条删除流**：任何 changes 流都无法报告一行已经不存在。

## 逐条删除事实或记忆

用户本人可以通过 JWT 树下的四条路由，逐条列出并删除自己的账本事实和抽取出的画像记忆（路径里的 `user_id` 必须与 token 一致，否则 403）：

- `GET /v2/comp/user/{user_id}/facts` 与 `GET /v2/comp/user/{user_id}/memories` 列出 `facts/changes` 与 `memories/changes` 导出的那些行，分别按 `first_seen_at` 与 `created_at` 从新到旧。
- `DELETE /v2/comp/user/{user_id}/facts/{fact_id}` 与 `DELETE /v2/comp/user/{user_id}/memories/{memory_id}` 删除一行：`204`；id 不是该用户的这类行时 `404`，重复删除也是。

另有两条路由按[事实分组](#事实分组)列出和删除：

- `GET /v2/comp/user/{user_id}/fact-groups` 每组列一项，附带组里的各行，按组内最早事实从新到旧排列。尚未放置的行自成一组。
- `DELETE /v2/comp/user/{user_id}/fact-groups/{group_id}` 删除调用那一刻组里的每一行，包括读取列表之后才放进来的行：`204`；该用户没有任何事实属于这个组 id 时 `404`。单行组里的那条事实如果之后加入了别的组，这个单行组就不存在了，删除它会得到 `404`；重新读取列表，就能在新的组里找到那条事实。

形状见 [api-reference.zh.md](api-reference.zh.md#get-v2compuseruser_idfacts)。每次删除在一个事务里删掉这些行，并为每一行往 `engine.row_deletions` 写一条墓碑（`kind`、该行原来的 `id`、`deleted_at`；没有 `user_id`，抹除也不碰这张表），所以删除一组会以每个成员一条 `fact` 墓碑的形式传到镜像。删除事实和删除分组都先拿该用户的事实分组锁，所以一组在删除过程中不会有行被放进来。之后再次抽取出同一句话，是一条新 id 的新行。

删除事实或分组还会把画像交给下一次重建，自己不调用模型。在同一个事务里、删掉账本行之前，它先 upsert 该用户的 `human_profile_state` 行：清空 `claimed_at`，让读过旧账本、仍在进行中的重建[什么都写不进去](#状态与触发)；`pending_facts` 加一；`last_fact_at = now`；`rebuild_failures = 0`；`rebuild_due = true`。清扫器在下一个 tick（默认每五分钟）重建这个用户，这之前的多次删除只花一次重建。剩下的事实若不再支持任何画像，重建会[清空它](#结果)。

删除记忆不需要更多动作：召回直接读表，也没有从它派生出的东西。

删除覆盖不到的地方：

- 事实的原文还留在抽取审计（`human_insights_events.payload`）和每日快照（`human_insights_snapshot`）里，只有抹除会删掉它们。
- 世界导演把近期抽取的记忆读进 prompt；它在删除之前写下的内容仍可能复述这条记忆。
- 逐轮原文记忆行原样保存用户的消息，这里既不列出也不能删除，仍可能被召回；关系层的行也一样。见 [memory-layers.zh.md](memory-layers.zh.md#归档与抹除)。
- 随 session 硬删除而级联消失的记忆没有墓碑。

## 抹除

`POST /svc/v1/users/{user_id}/erase` 只在设置了 `USER_ERASE_SECRET` 或 `SUPER_SECRET` 时挂载，删除 `engine.*` 里引擎关于该用户派生出的一切。它与导出 secret 分开，这样即使部署从不启用任何导出，抹除也能用。一次调用分两个事务完成：先单独提交墓碑，再删除、清空，并把 `erased_at` 往前移。

**删除**（行被移除）：

| 表 | 范围 |
|----|------|
| `human_profile_state`（最先删：它是把抹除与进行中的重建写入串行化的那把锁）、`user_metadata`（该用户的 [fame](affinity-model.zh.md#fame)）、`human_facts`、`human_insights`、`human_insights_snapshot`、`companion_insights_snapshot` | `user_id` |
| `companion_memories` | `user_id`（画像层与关系层） |
| `world_memories`、`world_states`、`world_enrollments`、`world_posts`（评论随帖子一起走）、`persona_story_insights`、`persona_story_memories`、`persona_story_events` | `owner_uid` |
| `persona_philia_events`、`persona_philias`、`persona_friths`（[角色之间的关系](world-system.zh.md#角色之间的关系)） | 该用户的 persona 实例 |
| `user_insights`、`user_insights_snapshot`、`character_insights`、`character_insights_snapshot`、`chat_scene_state`（她存下的地方和穿着） | 该用户的角色实例（`persona_instances.owner_uid`） |
| `relationship_scan_state`（四张里最先删：关系扫描的写入会在行锁下检查它，所以进行中的写入先落地、再被后面的删除删掉，之后才到的写入什么都不写）、`relationship_episodes`、`relationship_arcs`、`relationship_journal` | 该用户的角色实例 |

**清空**（行保留 id 和时间戳，内容清除）：

| 表 | 清除的内容 |
|----|-----------|
| `human_insights_events` | `payload` |
| `companion_decision_events` | `payload` |
| `chat_images_events` | `inputs`、`subject`、`caption`、`composed_prompt`、`last_failure` |
| `chat_vision_events` | `vision`、`image_url`、`last_failure` |
| `chat_video_events` | `inputs`、`prompt`、`last_failure`（经该用户各会话的消息限定范围） |
| `user_insights_events`、`character_insights_events` | `payload`（通过该用户的角色实例限定范围） |
| `chat_scene_events` | `scene`、`payload`（通过该用户的角色实例限定范围）；行保留失败列 |
| `companion_affinity` | `feeling_clause`、`feeling_clause_at`；数值是关系，不是人 |
| `companion_affinity_events` | `context` |

**写入：** 向 `engine.user_erasures (user_id, erased_at)` upsert 一行，它为两条删除流供数据，也标记该用户已不在（见下）。

响应是 `{user_id, erased_at, deleted: {table: n}, blanked: {table: n}}`；上面每张表都会列出，没有可做的就是 0。`blanked` 只统计仍然带有内容的行。

- **幂等。** 重复调用报告它还找到的行，什么都不剩时各处报 0，并把 `erased_at` 往前移，让错过第一次的镜像在删除流上再次收到通知。
- **顺序。** 在删除该用户的 session 或角色实例**之前**调用。几条 insight 链和关系扫描的表只以实例为键，所以只有实例行还在时才够得着它们。
- **抹除守得住。** `engine.user_erasures` 里有的用户就是已不在的用户。从第一次调用起，引擎不再为该用户写入事实、画像、记忆、按关系分开的 insight、关系扫描、fame，以及存下的地方和穿着，也不新建好感度行，dreaming 回填不再读他留下的聊天历史。所以保留聊天历史的部署不会把抹掉的数据重新生成出来，无论回填或清扫器什么时候再跑。该用户之后发来的消息照常回复，后处理不派生任何东西，也不发起模型调用。那一轮的审计行（`companion_decision_events`、场景主管的 `chat_scene_events` 行、画图与识图事件）照常写入，再调用一次抹除即可清空。墓碑提交时链还在跑的场景秘书不写行。[视频提示词路由](api-reference.zh.md#post-v2compsessionsession_idmessagemessage_idvideocompose)不为已抹除的用户启动任务（`404`），当时还在跑的任务也不会关闭它的行。
- **永久。** 没有任何路由能撤销抹除。要让某个用户回来，只能由运维方删除 `engine.user_erasures` 里他的那一行。
- **进行中的写入。** 已经拿到 session 锁的受保护写入会先完成，之后的删除会连它写下的一起带走。进行中的重建写不回画像：它在状态行的锁下写入，而抹除最先拿这把锁，之后它会发现用户已不在。仍然敞开的只有一条语句的宽度：一次写入的检查恰好在墓碑提交之前开始。调用前先停掉该用户的流量可以避开它，再调用一次抹除会删掉这样的行；此后不会再有新的写入。
- **调用失败。** 如果一次调用在第一个事务之后失败，墓碑已经在了：再调用一次即可把抹除做完。
- **不触碰。** 聊天历史（`chat_messages`、session、实例）属于调用方自己的删除流程。`relationship_scan_events` 只有计数和 id，保持原样。

之后新增的、带用户归属的表，会在新增它的那次改动里加入抹除。

## 审计

每次返回了响应的 LLM 调用都向 `engine.human_insights_events` 写一行，只追加。

| 列 | 含义 |
|----|------|
| `run_id` | 每次抽取运行一个，每次重建新开一个：一次重建的两次调用各自的行共用它，所以数重建次数要按 `run_id`。它同时是该运行触及的账本行的 `first_run_id` / `last_run_id`。 |
| `user_id` | 这次运行是为谁的画像。无外键。 |
| `session_id`、`message_id` | session 与所产出的助手消息（群聊取该轮最后一条）。`profile` 行上为 `NULL`：重建不是一个轮次。外键，`ON DELETE SET NULL`。 |
| `stage` | `facts` 或 `profile`。 |
| `status` | `ok`、`empty` 或 `parse_error`。 |
| `payload` | 见下。 |
| `generation_id` | 连到 `engine.llm_generations` 的 join key，`ON DELETE SET NULL`。账本写入降级时为 `NULL`。 |

| `stage` | `status` | `payload` |
|---------|----------|-----------|
| `facts` | `ok` | `{"facts": [...]}`：数组原样保留模型输出的内容，包括引擎忽略的项。 |
| `facts` | `empty` | 同样形状，但没有可用事实。 |
| `facts` | `parse_error` | `NULL`。 |
| `profile` | `ok` | 模型返回的 JSON 对象原样保留，包括 schema 之外的键，另加 `_half`（见下）。这次调用的那一半已被替换。 |
| `profile` | `empty` | 模型的 JSON 对象，其中没有可写内容，另加 `_half`。这次调用的那一半已被清空。 |
| `profile` | `parse_error` | `{"raw": "<回复的前 2000 个字符>"}`；provider 报了 `finish_reason` 时一并记下（`"length"`：被 `max_tokens` 截断），另加 `_half`。这次调用的那一半保留库里的值。 |

一次重建为每次返回了响应的调用各写一条 `profile` 行，所以至多两条，共用一个 `run_id`。`_half` 是引擎加进 payload 的键：写 `kinks` 以外所有字段的那次调用是 `"reality"`，另一次是 `"kinks"`。这些行在画像写入之后才写，而且只在重建的认领仍然有效时写；认领已经不在的重建一条也不写。

`stage = 'structured'` 的行（以及形如 `{"facts": [...], "details": [...]}` 的 `facts` payload）是此前流水线留下的历史，现在没有任何东西再写它们。传输错误不写行；账本为空、或只有从未跨 session 复现的 `transient` 事实的用户触发重建时，不发起调用，也不写行。

模型和 token 用量不在事件行上。抽取调用在 `llm_generations` 里记为任务 `insight_extraction`，重建记为 `profile_rebuild`，其 `session_id` 为 `NULL`：

```sql
SELECT e.run_id, e.stage, e.status, g.task, g.model, g.usage
FROM engine.human_insights_events e
LEFT JOIN engine.llm_generations g ON g.generation_id = e.generation_id
WHERE e.user_id = $1
ORDER BY e.created_at DESC, e.stage;
```

见 [llm-audit.zh.md](llm-audit.zh.md#llm-生成记录表)。payload 原样保存关于用户的抽取事实和画像值；抹除会把它们清空。

## 配置

| 设置 | 效果 |
|------|------|
| 存在 `[tasks.insight_extraction]` | 抽取运行。`filter_prompt` 必填且必须是普通字符串：空白拒绝启动，变体形状（数组或表）也拒绝启动。 |
| 没有 `[tasks.insight_extraction]` | 抽取关闭：无调用、无审计行、不写账本。已有的行仍由读取方提供，已排队的重建仍会运行。 |
| 存在 `[tasks.profile_rebuild]` | 提供重建的 `model`、`fallback`、`temperature`、`max_tokens` 与采样参数。任何形状的 `filter_prompt`（包括空白）都拒绝启动：prompt 归引擎所有。 |
| 没有 `[tasks.profile_rebuild]` | 重建用 `[tasks.insight_extraction]` 的参数运行，不用全局默认值。两者都没有时落到全局默认值。 |
| 存在 `[tasks.insight_structuring]` | 被忽略。 |
| `[tasks.profile_rebuild]` 下的 tier 块 | 拒绝启动。 |
| 用 `tasks` 限定范围的 `[[providers.<name>.body]]` 规则 | 按任务名精确匹配：抽取是 `insight_extraction`，重建是 `profile_rebuild`。 |

| 变量 | 默认 | 效果 |
|------|------|------|
| `PROFILE_REBUILD_DISABLED` | 未设置 | `1` 或 `true` 停掉闲置清扫器。计数触发仍会重建。 |
| `PROFILE_REBUILD_TICK_SECS` | `300` | 清扫间隔。`0` 同样停掉清扫器；无法解析的值保持默认。 |
| `PROFILE_REBUILD_IDLE_SECS` | `3600` | 用户最后一条新事实要放多久，清扫器才重建。 |
| `PROFILE_REBUILD_BATCH` | `20` | 每个 tick 重建的用户数，至少为 1。 |
| `FACT_GROUPING_DISABLED` | 未设 | `1` 或 `true` 停掉[事实分组](#事实分组)清扫器。什么都不放置，每行都作为自成一组列出。 |
| `FACT_GROUPING_TICK_SECS` | `60` | 清扫间隔。`0` 同样停掉清扫器；无法解析的值保持默认。 |
| `FACT_GROUPING_BATCH` | `500` | 每批、每次 embedding 调用的行数，限定在 1..=1000。embedding 后端单次请求能收的条数更少时，要设成不超过它的上限，否则每一批都会失败。 |
| `FACT_GROUPING_THRESHOLD` | `0.96` | 一行与组的首条事实之间要达到的余弦相似度，达到才加入该组。超出 (0, 1] 的值保持默认。写入用 voyage-4-large 的部署设 `0.94`。 |
| `INSIGHTS_EXPORT_SECRET`、`FACTS_EXPORT_SECRET`、`USER_ERASE_SECRET`、`GENOME_WRITE_SECRET` | 未设置 | 挂载各自的子树，见[上文](#导出与删除)。 |
| `SNAPSHOT_DISABLED`、`SNAPSHOT_CRON`、`SNAPSHOT_TZ` | | 每日快照。 |

计数阈值（20）和 600 秒的认领过期时间是常量，不是设置。见 [model-config.zh.md](model-config.zh.md#任务名) 与 [deploying.zh.md](deploying.zh.md#運維注意事項)。

## 运维须知

- **升级会回填账本，并为每个画像行排一次重建。** 回填迁移以 Postgres `NOTICE` 报告计数，形如 `events=<n> seeds=<n> pending=<n>`。`events` 是由审计事件建出的账本行数；`seeds` 是由当前画像值播种的行数（证据类型 `legacy_profile`）；`pending` 是排队等重建的用户数。只有当前有画像行的用户会被处理，所以没有画像行的部署什么都不回填。
- **重建排空的成本是每个排队用户一次 LLM 调用**，所以部署之后预计有 `pending` 次调用，由闲置清扫器按每 `PROFILE_REBUILD_TICK_SECS` 处理 `PROFILE_REBUILD_BATCH` 个用户的节奏排空。在用户首次重建之前，他原来的画像行继续服务注入。清扫器关闭时，每个排队用户会在他下一次抽取运行时被重建，因为队列是按计数阈值播下的。请在部署前为 `[tasks.profile_rebuild]` 定好规格：抽取已关闭且没有 `[tasks.profile_rebuild]` 块时，排空会跑在全局默认模型上。`PROFILE_REBUILD_DISABLED=1` 可以阻止排空运行，而抽取关闭时再没有别的东西会触发重建。
- **领域重分类归部署负责。** 回填的行保留旧的 `sexuality` 与 `health` 领域；拆出 `kink` 与 `mental_health` 只作用于新事实。引擎不带重分类器：想把旧行拆开的运维方，自己跑一遍离线流程去更新 `engine.human_facts.domain`，除 `UPDATE` 权限外不需要别的。重新打标签不会排队重建；更正后的领域会在该用户下一次重建时被读到。要手动排一次，把该用户 `human_profile_state` 行的 `pending_facts` 设为大于 0，并把 `last_fact_at` 设成早于闲置时长。
- **镜像画像、记忆或事实的部署必须消费两条删除流**，并且在删除用户的 session 之前先调用抹除。
- **升级到事实分组时，已有账本会整体算一次向量来放置。** 迁移 `0090` 之后，每一条已有的行都未放置、自成一组；清扫器从旧到新一批接一批地放置。4 万行短事实的账本大约要 80 次 embedding 调用、约 60 万 token。一行放置之前，它都作为自成一组列出。
- **换写入用的 embedding 模型就要重新分组。** 不同模型的向量不能互相比较。要用新模型从头重新分组，执行 `UPDATE engine.human_facts SET embedding = NULL, group_id = gen_random_uuid();`，让清扫器重新放置所有行。组 id 会变，手里拿着旧 id 的客户端会得到 `404`。

## 已知限制

- 一个事实分组里可能有相差一个细节的事实（在实测阈值下约九对里有一对），删除一组会删掉每个成员；分组列表会先把它们都列出来。
- 与组里某个后来成员相近、但与首条事实不够相近的说法，会自成一组。
- 新事实在下一次清扫之前自成一组。
- 一条插入如果在同一用户更晚的事实已被放置之后才提交，可能成为所在组的首条事实，让之后的一条事实经由它加入。
- 删除一组时，若同一瞬间有一次抽取运行同时更新这组里的两条事实，可能死锁；PostgreSQL 会中止其中一方，于是要么删除失败，要么那次运行的事实没有记下。
- 单独删掉一组最早的那条事实，会让这一组在从新到旧的顺序里挪位置，正好在那时翻页可能跳过或重复这一组。
- 多个实例都开着事实分组清扫器时，可能各自为队列最前面的行算向量：分组结果相同，embedding 的花费不同。
- 计数以抽取运行为单位，而一轮产出多条助手消息时，会针对同一条用户消息按每条消息各跑一次抽取，所以一句话可能被计多次、读成 `repeated_in_session`。
- `session_count` 在事实于两个 session 之间交替出现时可能多计。
- 一条事实始终保留首次出现时的标签，即使之后的出现会给它打别的标签。
- 画像的新鲜度等于它上一次重建：最后一条新事实之后，最长可滞后一个闲置时长。
- 账本超过预算时，每次重建读的是选出的一部分：长期的现实事实只要放得下就全部进，其余取复现最多的。
- 画像只在用户有新事实时重建：选材方式的改动到不了已经不再写的用户。
- 重建返回了没有可写内容的结果时，这批事实作为残余被接受，不会重试，画像被清空。
- 删除事实不会删掉[按钮次数](#按钮次数)：某个偏好的事实都删光了，只要那些点击还在 60 天内，`kinks` 里仍可能出现它。
- 删除一条事实后，它的原文仍留在审计与快照里，直到抹除。
- 没有任何代码路径清理 `engine.human_insights_snapshot` 或 `engine.human_insights_events`。

## 源码

- `crates/eros-engine-store/src/human_fact.rs` —— 词表、`FactInput`、`HumanFactRepo::upsert_run`、复现档位
- `crates/eros-engine-store/src/profile_state.rs` —— `REBUILD_K`、`MAX_REBUILD_FAILURES`、`bump`、`claim`、`claim_due`、`refresh_claim`、`finish_ok`、`finish_failed`（全部按令牌守卫）
- `crates/eros-engine-store/src/human_insight.rs` —— 19 个字段、`project_profile`、`is_placeholder`、`write_halves_if_claimed`、`clear_profile_if_claimed`、`list_changes`
- `crates/eros-engine-store/src/erasure.rs` —— `erase_user`、删除与清空的表清单、删除流
- `crates/eros-engine-store/src/row_deletion.rs` —— `engine.row_deletions`、行删除流
- `crates/eros-engine-store/src/insight.rs` —— `InsightEventRepo`
- `crates/eros-engine-server/src/pipeline/post_process.rs` —— `extract_insights`、`extract_facts`、`parse_fact_objects`、`record_facts`
- `crates/eros-engine-server/src/pipeline/profile_rebuild.rs` —— `select_reality`、`select_stated`、`select_roleplay`、`rebuild_user`、清扫器、三个预算
- `crates/eros-engine-server/src/pipeline/press_habits.rs` —— `habit_lines`、计数的动作、时间窗与门槛
- `crates/eros-engine-server/src/prompt.rs` —— `facts_user_message`、`REALITY_PROFILE_SCHEMA`、`KINKS_PROFILE_SCHEMA`、`reality_rebuild_prompt`、`kinks_rebuild_prompt`
- `crates/eros-engine-server/src/pipeline/handlers.rs` —— `human_insights_to_bullets`
- `crates/eros-engine-server/src/pipeline/voice.rs` —— 引导快照
- `crates/eros-engine-server/src/pipeline/snapshot.rs` —— 快照清扫器
- `crates/eros-engine-server/src/routes/svc.rs` —— 三棵 `/svc/v1/*` 子树与 `rows/deletions`；`routes/mod.rs` 按各自的 secret 挂载
- `crates/eros-engine-server/src/routes/user_rows.rs` —— 用户本人的事实与记忆列表和删除
- `crates/eros-engine-server/src/routes/companion.rs` —— `GET /comp/user/{user_id}/profile`
- `crates/eros-engine-llm/src/model_config.rs` —— `resolve_insight_extract`、`resolve_profile_rebuild`、`validate_structuring_prompt_unset`
- `crates/eros-engine-store/migrations/0000_baseline.sql`
- `examples/model_config.toml` —— `[tasks.insight_extraction]` 与 `[tasks.profile_rebuild]`
- 设计：[2026-10-26-insights-2-fact-ledger-design.md](superpowers/specs/2026-10-26-insights-2-fact-ledger-design.md)、[2026-11-10-row-deletion-and-deletion-stream-design.md](superpowers/specs/2026-11-10-row-deletion-and-deletion-stream-design.md)、[2026-12-23-action-press-counts-design.md](superpowers/specs/2026-12-23-action-press-counts-design.md)
