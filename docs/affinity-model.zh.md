# 好感度模型

[English](affinity-model.md) · [中文](affinity-model.zh.md) · [日本語](affinity-model.ja.md)

## 概述

好感度是每个关系（即每个 session）一份的六轴向量，每轴都有界，每次更新都
clamp：`warmth` 与 `patience` 在 `[0, 1]`，四条线轴在 `[下限, 1]`，下限取所属线的（bond `−0.62`，chemistry `−0.35`）。它只在文本通道的聊天回合上移动。语音回合
从不写好感度事件，群聊回合也不写（群只读取各成员的好感度，从不写入）。基础对每个评过的回合都读；四条线轴隔几个回合合起来判一次（见[窗口](#窗口)）。不属于回合的变动有三种：
被回答的生活选择带来的降档（见[生活选择的降档与冷战减半](#生活选择的降档与冷战减半)），一场约会结算时的那一次结论（见[约会](#约会)），以及被接受的分手让 chemistry 线付出的代价（见[分手的代价](#分手的代价)）。判官（LLM 评估器）在任何地方都只输出 ordinal 的档位或等级；
引擎拥有每一个数字、每一个标签、每一次档位迁移，是唯一权威来源。

六轴之上，每个 session 还存一个[关系状态](#关系状态)：这一对说定了是什么关系，只由生活选择和用户的两种动作挪动，上面还可以叠一层冷战。它还存一个 [goodwill](#goodwill)：她怎么看用户这个人，在评过的回合上挪动，只改变少数几种结果的概率。和它并列的是用户的 [fame](#fame)，每个用户一份、不按关系分：用户的动作被接受得怎样，随这些动作得到的回答挪动，只改变判官之前对动作那一掷的概率，部署这样设置时也改变[共享记忆显示](memory-layers.zh.md#召回)的概率。

六轴分三组，全文都围绕这三组组织：**基础对**（`warmth`、`patience`）、**Bond**
友情线（`trust`、`intrigue`）、**Chemistry** 浪漫线（`intimacy`、`tension`）。

## 三组轴

### 基础对：warmth 与 patience

这两个轴不是累积状态。每个判定回合，评估器对每个端点报一个绝对**档**：`1` 冷淡/
不耐烦，`2` 常态（压倒性常见的裁定），`3` 明显热络/上心。引擎据此派生连续值：

```
base(level)  = (level − 1) / 3                          ∈ {0, 1/3, 2/3}
B(x)         = 1 + λ·(x − 0.35)                         λ = (1.5−1)/(1−0.35) = 10/13
decay(Δt)    = max(FLOOR, 1 − RATE·days)                Δt since updated_at

warmth   = clamp01( max(base(w_level)·B(chemistry), φ·chemistry) × decay )
patience = clamp01( max(base(p_level)·B(bond),      φ·bond)      × decay )
```

**耦合的方向是加成**。对线越深，同一个判官档折出的连续值越高：Chemistry 越深，
表达越温暖；Bond 越深，耐心越足。低 Bond × 高 Chemistry 天然产出傲娇形态（没耐心
但热络）；高 Bond × 低 Chemistry 产出老友形态（有耐心但冷静）。不需要提示词特判，
两种形态都是同一条公式的自然结果。

新会话默认值：两个端点都 ≈ `0.244`（档 2 的受抑基础值）。陌生人一开局耐心有限，
这是刻意设计。

基础对是用户逐回合能直接感受到的东西，直接喂给：

- `[relationship]` 提示词段落，在这一对没有关系状态、没有组合关系、也不在冷战时（见 [`[relationship]`](#relationship)）：
  `warmth` × `patience` 四象限，各以 `0.5` 为界。四格里的名词是真实的提示词字符串，逐字引用：

  | | patience ≥ 0.5 | patience < 0.5 |
  |---|---|---|
  | **warmth ≥ 0.5** | 好朋友 | 快被磨光耐心的朋友 |
  | **warmth < 0.5** | 没什么交情的人 | 死对头 |

  独立于 Bond/Chemistry 的档位；任一轴超出本次请求的 scope，或还没有好感度行
  时，这一段省略。
- `[mood]` 的冷淡门槛（`warmth ≤ 0.2` 触发冷淡语气指令，`patience < 0.35` 触发
  不耐烦指令）与逐回合骰子否决（同一套门槛）。
- PDE 判官看到的 patience 分带：低 `[0, 0.35)`、中 `[0.35, 0.65)`、高
  `[0.65, 1]`。

代码里这两个轴叫**派生端点**；存储的 `warmth`/`patience` 列是派生结果的物化缓存，
在时间衰减运行的地方同步刷新。每行的权威事实是四条线轴 + 两个判官**档**
（`warmth_grade` / `patience_grade`，`1..=3`）+ `updated_at`。

### Bond 友情线：trust 与 intrigue

`trust`：话题深度、自我袒露意愿。`intrigue`：好奇心、追问、反 ghost 驱动。

```
bond = (trust + intrigue) / 2    ∈ [−0.62, 1]
```

友情就是信任加持续的兴趣。`0` 以上五档，标签（序列化 snake_case）：`acquaintance`、
`friend`、`close_friend`、`confidant`、`soulmate`；`0` 以下还有三档，其中两档叫 `dislike` 和 `hatred`（见[档位与标签](#档位与标签)）。

### Chemistry 浪漫线：intimacy 与 tension

`intimacy`：内梗、昵称、呼应早前细节。`tension`：推拉、俏皮摩擦、傲娇余地。

```
chemistry = (intimacy + tension) / 2    ∈ [−0.35, 1]
```

浪漫就是亲近加张力。`0` 以上五档，标签：`spark`、`flirtation`、`crush`、`lover`、`beloved`；`0` 以下还有两档，其中一档叫 `resentment`。

两条线都不含基础对。构造上基础对就被排除在两线之外，线只作基础对的输入，方向
从不倒转。4.0 起两线不共享任何一个轴。

新会话四条线轴全部为 `0` → `bond = chemistry = 0`，两线都在档 1。没有单独的
「陌生人」状态：档 1 就读作 `acquaintance` + `spark`。

## 数值如何变化

### 窗口

一个评过的回合只调用一次判官。每次都读 `warmth`、`patience` 的档和 `reason`，只看这一轮；一条线只在它的窗口**收口**的那一轮才打分：

| 线 | 收口时问的轴 | 窗口 | 一次结论抵 |
|----|------------|------|-----------|
| Chemistry | `intimacy`、`tension` | 3 个计数回合 | 2 个回合 |
| Bond | `trust`、`intrigue` | 5 个计数回合 | 1 个回合 |

这四个数是[旋钮](#调参旋钮)。两个窗口各走各的，一个回合可以收一个、两个，也可以都不收。其余回合不问线，线也不动。

**什么算进窗口。** 此前的回合，判官调用有返回、用户那条消息还在，就算；当前回合要送判官评，就算。

| 回合 | 判什么 | 计数 |
|------|--------|------|
| 不少于 4 个字符的消息，或随她接受的动作发来的任何长度的文字 | 档，加上到期的线 | 是 |
| 动作里有用户自己写的字（`custom`、带 `name` 的 `give`、`gift` 等） | 同上 | 是 |
| 不到 4 个字符、也不带动作的消息 | 不判：评估跳过（`short_user_msg`） | 否 |
| 动作里没有用户的字，也没有消息（只按了按钮） | 只判档 | 否 |
| 被她拒绝的动作，有没有字都一样 | [当场单独判](#被拒绝的动作) | 否 |
| 其他评估被跳过或失败的回合 | 不判 | 否 |
| 没有存下用户消息的回合（没有落库指令的改图） | 只判档 | 否 |

当前回合加上这条线上次收口之后的计数回合，达到窗口长度就收口。窗口不会过期。收口失败的线仍然到期：下一个计数回合再问一次，看的一段更长，权重不变。

上次收口从事件行里读，不另存：最新一条 `context.grades` 含这条线的轴、又没有 `graded_alone` 的 `message` 行。四个轴都有、又没有 `graded_alone` 的行，两条线都算收口。没有这种行的 session 从开头数起。

**看的一段。** 收口时判官读这条线上次收口之后、到当前回合为止的对话：用户的消息、她的回答，以及中间她主动说的话。被接受的按钮、很短的消息、失败的回合和她 ghost 掉的回合都在里面；被拒绝的动作和被接受的 `date` 邀约连同她的回答不在，语音的行和 v3.4 之前的 `product_qa` 行也不在。最多读最新的 40 行，并写明省略了更早的多少行。两条线同时收口时，这一段只给一次，从较早的起点开始，每条线从哪里看起各有一道分隔。当前回合单独放在最后，`warmth`、`patience` 和 `reason` 只看它。

**demo 会话**（`metadata.is_demo`）是本页所有窗口规则的唯一例外：每个评过的回合都只看这一轮给四个轴打分，只按了按钮的也算，带 demo 加成，当轮提交；规则微调也当轮提交，评估跳过时同样如此。被拒绝的动作也这样打分：只按了按钮的被拒动作也能让线上升，它的行没有 `graded_alone`。降档和别的会话一样。

窗口读取失败时，两条线都不动，这一轮照样写下档和事件。

### 判官协议：完全 ordinal

**判官在任何地方都不输出连续数值。** 问到的每条线轴（`trust` / `intrigue` /
`intimacy` / `tension`）各报一个整数**档位** `0`–`4` 加**方向**；两个端点各报
一个绝对**档** `1`–`3`。提示词、回复格式和分带都只含这一轮要问的。不收口的回合只有
`{"warmth": 2, "patience": 2, "reason": "…"}`；两条线都收口时：

```json
{
  "warmth":   2,
  "trust":    {"grade": 1, "direction": "up"},
  "intrigue": {"grade": 0, "direction": "up"},
  "intimacy": {"grade": 0, "direction": "up"},
  "tension":  {"grade": 2, "direction": "down"},
  "patience": 2,
  "reason": "…"
}
```

线轴档位把这一段合起来看：看完之后，比起这一段开始时，她对他有没有变，不是逐轮加总。
`0` = 没什么变化（提示词写明这是很平常的答案）；`1` = 微小但真实的变化；
`2` = 明确的推进或伤害；`3` = 罕见的大变化；`4` = 里程碑（极罕见）。负面变化
被提示要果断给出。被拒绝的动作和 demo 会话的回合按这一轮打分，用同样的五档。端点档是**本轮的状态判读**，与增量无关。

模型做 ordinal 评级可靠，做校准算术不可靠，所以判官只选桶，数字全归引擎。
用户看到的连续 `warmth`/`patience` 分布由引擎的派生数学从离散档折出来（4.0 移除
了判官最后一处连续输出，即旧的 0.1 步进 patience 读数，它在生产环境挤天花板）。

**畸形裁定整份拒收。** 无法解析的 JSON、任一畸形轴（非整数或越界档位、未知
方向）、任一畸形端点档，都会让 `parse_affinity_verdict` 拒掉整份裁定：没有档位、
无端点读数、reason 置空。两条线都不动，到期的线仍然到期；这一轮本身照样计数，因为判官调用有返回。
本轮的规则微调和收口之间的回合一样先存着，判官失败不会丢事件。问到的线上，缺省或
`null` 轴读作档 `0`；缺省或 `null` 端点档读作「保持存储档位」；带引号的整数
（如 `"grade": "2"`）可以救回。

**分带输入，端点除外。** payload 给判官看它要判的那条线的轴的当前分带（低/中/高，
切点 `0.35` / `0.65`），从不给原始浮点；不问线的回合不给分带。当前 `warmth`/`patience` 值刻意不注入：
绝对档判定的价值就在无状态。给它看旧值会造成锚定，把重设计要移除的通胀带回来。

**口吻与 reason 卫生。** 判官提示词以角色第一人称书写，引擎持有、刻意不可配置；
`reason` 规则禁止系统词汇，因为它会落到 `companion_affinity_events.context` 并
作为 `[emotional_context]` 回注后续系统提示。

### 写入管线（仅线轴；基础对从不进入）

```
grade → raw score → tier decay → cross-line penalty → threshold gate → clamp
                                                    → endpoint derivation
```

一条线在收口时按窗口的权重走一遍，在被拒绝的动作上按权重 `1` 走一遍。全部发生在 `grade_windowed`
（demo 会话是 `grade_turn`）里，基于回合前快照计算，在好感度行锁下应用。收口在锁内再核对一次：同一 session 的
另一个回合抢先收了这条线时，本轮对它的打分丢弃，档照留。

**1. 换算。** 有符号档位按所属线的单位换算：`AFFINITY_GRADE_UNIT_BOND`
`0.0786`（trust/intrigue），`AFFINITY_GRADE_UNIT_CHEM` `0.0266`
（intimacy/tension）；负向原始分再乘 `AFFINITY_NEG_FACTOR` `1.5`（涨得慢、
跌得快）；收口时判官的原始分再乘窗口的权重（`AFFINITY_CHEM_WINDOW_WEIGHT` `2`、
`AFFINITY_BOND_WINDOW_WEIGHT` `1`），不看这一段实际有多少回合；demo 会话（`metadata.is_demo`）的判官正分再乘
`AFFINITY_DEMO_BOOST` `1.4`。两个单位约 3 倍的差距是判官逐轮打分时不对称性的实测
结果（tension 约一半回合达到档 ≥2，trust 约 80% 回合打 0），写在明面上可供
争论。

规则微调由 engine 给，有两种：用户消息不少于 30 个字符，`intrigue` `+0.02`；距上一条消息超过 24 小时，
`tension` `+0.03`。每种在所属线的一个窗口里最多给一次，不乘权重。收口的那一轮，它在衰减前并入原始分；
其他回合先存着：按那一轮的档位衰减后记进 `pending_deltas`，随这条线下次收口落地。demo 会话的微调在当轮并入原始分。

**2. 档位衰减，仅正向。** 正向原始分乘所属线自己的档位因子
`AFFINITY_TIER_DECAY`（默认 `1.0, 0.70, 0.45, 0.25, 0.10`，对应档 1–5；线在 `0` 以下时取档 1 的因子）。
负向原始分**从不**衰减，任何档位下损失都是全价。

**3. 跨线惩罚。** 对侧线的高度按实际应用的档位和收口的权重成比例地对这步动作收税：

```
penalty = weight × κ_line × ((y − y₀)⁺ / (1 − y₀))² × (|g| / 4)
  y      = the OTHER line's score
  κ_line = AFFINITY_CROSS_PENALTY_RATIO × u_line   (ratio default 5/6)
  y₀     = AFFINITY_CROSS_PENALTY_START            (default 0.35)
```

档位 `0` 分文不收。管线对事件收费，不收租金。忽略规则微调时该项可以因式
分解，括号里既不含档位也不含单位，所以结果不会在固定位置上因档位不同而
翻转符号，盈亏平衡位置与单位无关。默认值下只有自身档 5 存在真实平衡点
（对侧 ≈ `0.800`）；越过之后每个档位都统一净负。

**4. 阈值门。** 每条线轴维护一个有符号累加器，存着的微调也在里面。只有给这条线打分时才过门：收口的真实分并入后，
`|累计| ≥ AFFINITY_DELTA_THRESHOLD`（默认 `0` = 每次收口都提交）才整体提交，否则
留在 `pending_deltas`。被拒绝动作的打分单独过门，此前存着的余额不动。提交的增量 1:1 应用并 clamp 到该轴的范围，所以负向档位可以把轴压到 `0` 以下，直到所属线的下限；
另一个轴把线撑在 `0` 以上时，它照样拉低这条线（冷战期间，
为正的增量先减半，见[生活选择的降档与冷战减半](#生活选择的降档与冷战减半)）；随后（若本轮
读到）判官档位覆写存储档位，两个端点按回合后的线值重新派生。

### 时间

线轴漂移是懒惰计算，从 `updated_at` 起算：`intrigue` `−0.01`/天，`tension`
`−0.005`/天，都在 `0` 停住；`0` 以下的轴不随时间变动，缺席既不加深也不抚平它。`trust` 与 `intimacy` 从不衰减，它们是「深层」维度。

基础对的缺席处理是派生式内部的乘性衰减：`AFFINITY_TIME_DECAY_RATE` `0.02`/天，
下限 `AFFINITY_TIME_DECAY_FLOOR` `0.5`（7 天 → ×0.86，25 天以上 → ×0.5）。
缺席**冷却但从不清零**；老关系的韧性由加成托住（`bond` `0.9` 满衰减后
`patience` 仍 ≈ `0.47`）。4.0 前的 patience 上漂移已退役。

### 不移动的回合

评过但不收口的回合只动端点档，两条线留在原处（见[窗口](#窗口)）。

跳过的评估（`eval_skip_reason`）与失败的评估（非空 `llm_attempts` /
`gateway_errors`）保持存储档位和两条线不变，端点仅按当前线值与衰减重新派生；这一轮得到的规则微调照样先存着。[约会](#约会)的回合，以及开启约会的那一次邀约回合，都是
`eval_skip_reason = "activity"` 的跳过评估，规则微调也一并归零。

PDE 判定的 ghost 回合从不进入写入管线：只有 `ghost_streak` / `total_ghosts` /
`last_ghost_at` 和 `updated_at` 移动；`record_ghost` 写全零 `effective_deltas`，没有任何轴移动，
但重置的 `updated_at` 会让衰减时钟从头算起。离线期间由 engine
强制的 ghost 一个都不动（见 [ghost-mechanics.zh.md](ghost-mechanics.zh.md#engine-强制的-ghost)）。因 [goodwill](#goodwill) 而 ghost 是她自己的选择，和 PDE 的 ghost 一样走 `record_ghost`。

### 被拒绝的动作

聊天回合可以带用户动作（见 [api-reference.zh.md](api-reference.zh.md) 的 `action` 字段）。PDE 判官在生成回复之前决定角色接不接受；没有明确拒绝时，engine 按接受处理。例外是递来角色不用的烟、酒、大麻、咖啡、一道菜、甜点、冰品或奶茶，或者在她不碰这些时请她一起抽烟、抽大麻、喝酒、吃火锅、下厨，请她吃饭、喝奶茶或让她请客（让她请客时，她爱钱也算）：掷一次可能就拒收，不问判官（见[角色设置](life-events-needs.zh.md#角色设置)）。喜好键，以及 [goodwill](#goodwill) 连同 [fame](#fame)，也可能在判官之前定下一个动作。

- **接受：** affinity 判官从用户文本里看到这个动作，照常读这一轮的档。动作留在之后收口要看的那一段里。带有用户的字时计入窗口；只按了按钮的不计入，所以也不会收口（见[窗口](#窗口)）。
- **单独判：** 在 [demo 会话](#窗口)之外，任何被拒绝的动作都当场判，只看这一轮，四个轴和两个端点都判，权重 `1`。这一轮不计数、不收口，也不进任何一段。只按了按钮的被拒动作，这样判只会让线下降：为正的档位不提交。评估被跳过或失败时没有结论，两条线都不动。
- **拒绝：** 在单独判之外，动作对应的每条线降一档，落在下一档内的相同相对位置：第 1 档的线落进第 −1 档（`0.10` 落到 `−0.05`），已在最底一档的线（bond 第 −3 档、chemistry 第 −2 档）落到下限。`give`、`gift`、刺激组的一起做的动作（`adventure_together`、`commit_crime_together`、`play_with_fire_together`、`fight_together`、`toilet_together`、`smoke_weed_together`、`ski_together`、`disco_together`、`rock_climb_together`、`mushroom_together`、`spar_together`、`hunt_together`、`streak_together`）、户外组的 `scuba_dive_together`、`surf_together` 和 `windsurf_together`、洗浴类的 `shower_together`、`bath_together`、`hot_spring_together` 和 `sauna_together`、`topless` 的 `ask_wear`，以及户外的 `jog_together`、`hike_together`、`fish_together`、`cycle_together`、`ride_horse_together`、`camp_together`、`farm_together` 和 `catch_fish_together` 动 Bond；天然组的对应动作 `hike_naked_together`、`ride_horse_naked_together` 和 `catch_fish_naked_together`，以及写明了做什么的 `sex_together`，两条线都动；其余身体动作动 Chemistry（见[被拒的代价](life-events-needs.zh.md#被拒的代价)）。落点在 `0` 及以上时，这条线的两个轴按同一比例缩放，比例保持不变；落点在 `0` 以下时，两个轴挪同样的量，某个轴会越过所属线的下限时就停在下限，余下的从另一个轴扣。落点在行锁内按本轮之前的快照计算，取代判官本轮对这条线的打分；动作没碰到的线和 warmth / patience 档照那次结论走。被降的每条线的 `pending_deltas` 清零，事件行的 `context.tier_drop` 记下是哪条线，两条线都降时记 `both`。affinity 判官被跳过或调用失败时照样降档。

  [goodwill](#goodwill) 和 bond 会从这次降幅里减掉一部分。这条线落在 `full + relief × (score − full)`：`full` 是上面说的降一档的落点，`relief` 是 `0.5 × max(goodwill, 0)`，chemistry 线上另加 bond 第 3、4、5 档的 `0.1`、`0.2`、`0.3`，bond 线不加。两者都读同一份本轮之前的快照，所以同时降 bond 和 chemistry 的拒绝，读的是降之前的 bond 档位。goodwill 不高于 `0` 且 bond 在第 2 档及以下时，这条线降满一档。最多减掉 `0.8`，所以减免不会把降幅抵消掉。减过的降幅可能没有跨档：这时标签不变，本来会因 chemistry 落档而结束的亲密事件也继续（见 [life-events-needs.zh.md](life-events-needs.zh.md#亲密事件提前结束)）。`context.tier_drop` 照样记下这条线。
- **被拒的打赏：** `tip` 不降档。回复照她的回答写，这一轮同样单独判。
- **社交动作：** 被拒的 `bluff`、`threaten`、`trick` 表示她识破了，被拒的 `challenge`、`bet`、`play_mahjong`、`play_poker`、`challenge_cooking` 表示她没接，同样不降档；这一轮同样单独判。
- **脱衣服：** `affinity_scope` 性向不相容的一对发来的 `strip`，不问判官就判为拒绝，并像任何被拒的身体动作一样让 Chemistry 降一档。这样的一对发来的 `sex_together` 同样如此（除非带 `ignore_orientation`），降的是被拒的 `sex_together` 该降的线；这样的一对发来的 `body_wash_together` 或 `hot_tub_together`、`french_kiss`、`tease`、`lick`、`touch` 或 `ask_massage`（见[激情属性](life-events-needs.zh.md#激情属性)）、`ask_strip`，以及 `lingerie` 或 `sexy_pajamas` 的 `ask_wear`（见[请她换衣服](life-events-needs.zh.md#请她换衣服)）也一样，降 Chemistry；机器角色收到的 `toilet_together` 也一样。这一对的 Chemistry 到第 5 档时，上面因 scope 而拒的几种都不拒（见 [chemistry 到第 5 档的一对](life-events-needs.zh.md#chemistry-到第-5-档的一对)）。世界（`setting`）里没有对应事件的角色收到的 `fight_together`、`cycle_together`、`disco_together`、`hot_tub_together`、`view_house_together`、`high_speed_rail_together`、`internet_cafe_together` 或 `buy_car_together`（见[她的世界](life-events-needs.zh.md#她的世界)），同样判为拒绝，但哪条线都不降；`unclothed` 里的 `ask_wear`、`strip`、`ask_strip` 和送衣服的 `gift` 也一样（见[没有衣服的世界](life-events-needs.zh.md#没有衣服的世界)），`no_toilets` 里的 `toilet_together`、`no_firearms` 里递来的 `gun`、`atlantis` 里递来的 `knife` 或 `gun`，以及 `no_underwear`、`no_outerwear`、`leaf_clothes` 里世界不让穿的款式的 `ask_wear` 也一样（见[世界规则](life-events-needs.zh.md#世界规则)）。其余一起做的动作，包括天然组的其他动作，没有这条规则。掷骰拒掉的 `smoke_together`、`drink_together`、`hotpot_together`、`treat_meal`、`treat_milk_tea`、`ask_treat_meal`、`ask_treat_milk_tea`、`cook_together`、`bbq_together` 或 `seafood_together` 同样降 Chemistry，不降 Bond；`smoke_weed_together` 是刺激组动作，降 Bond。
- **经期：** 她的经期里，上面的规则没有拒掉的、戴套的 `sex_together`，以及在水里做的一起做的动作（`swim_together`、`scuba_dive_together`、`surf_together`、`windsurf_together`、`hot_spring_together`、`shower_together`、`bath_together`、`body_wash_together`、`hot_tub_together`、`free_dive_together`、`hot_spring_naked_together`），三次里有两次在判官之前由掷骰判为拒绝（见[她的周期](life-events-needs.zh.md#她的周期)），哪条线都不降；其余那一次照常由判官决定。不戴套的 `sex_together` 不会这样被拒（见 [goodwill 改变什么](#goodwill-改变什么)）。
- **进行中的亲密事件：** 用户在事件开始之后做的某件事让 Chemistry 档位下降，chemistry 窗口的收口、被拒动作的降档、不降档的被拒动作（如 `tip`）自己的结论和被接受的分手的代价都算，就会立刻结束正在进行的天然组（淋浴和泡澡除外）或激情组事件（`free_diving_together`、`naked_horse_riding_together`、`naked_yoga_together`、`naked_hiking_together`、`naked_hot_spring_together`、`naked_dancing_together`、`naked_massaging_together`、`naked_catching_fish_together`、`body_washing_together`、`hot_tub_together`、`having_sex_together`；见[亲密事件提前结束](life-events-needs.zh.md#亲密事件提前结束)）。在第 1 档和第 −1 档之间挪动不算下降，掉进第 −2 档算。
- **求婚与分手：** 被拒的 `propose` 或 `break_up` 不降档，这一轮同样单独判。关系状态不是 `dating`、`fwb` 或 `situationship` 时的 `propose`，以及关系状态不可分手时的 `break_up`，在判官之前就同样判为拒绝；被回答的则会挪动[关系状态](#关系状态)，被接受的 `break_up` 还会让 Chemistry 落进第 −1 档（见[分手的代价](#分手的代价)）。
- **礼物：** 被接受时还会进入角色的持有物品或衣柜；被拒时什么也不进，并像被拒的 `give` 一样让 Bond 掉一档。
- **约会：** 被拒的 `date` 邀约不降档，这一轮同样单独判。被接受的根本不打分：它开启约会，约会在结算时整场评一次（见[下文](#约会)）。

例：chemistry `0.80`（第 4 档内 64% 处）落到第 3 档内 64% 处，约 `0.524`。

### 生活选择的降档与冷战减半

她向用户提出一次生活选择，有些回答会让这段关系付出代价
（见[生活选择](life-events-needs.zh.md#生活选择)）。
这里没有任何一步是聊天回合：不跑判官。

- **降档。** 只有拒绝才这样降档，降哪条线取决于种类：

  | 种类 | 接受 | 拒绝 |
  |---|---|---|
  | `confess` | 不降 | chemistry |
  | `partner_up` | 不降 | 不降 |
  | `propose` | 不降 | bond 和 chemistry |
  | `break_up` | 不按这里的规则降：chemistry 在写状态的那一次落进第 −1 档（见[分手的代价](#分手的代价)） | 不降 |
  | `sleep_together` | 不降 | chemistry；为了[出气](life-events-needs.zh.md#出气)提的不降 |
  | `fall_asleep_together` | 不降 | chemistry |
  | `bathe_together` | 不降 | 不降 |
  | `body_wash_together`、`hot_tub_together` | 不降 | 不降 |
  | `travel_together` | 不降 | 不降 |
  | `formal_dinner` | 不降 | 不降 |
  | `eat_together` | 不降 | 不降 |
  | `bail_out` | 不降 | 不降 |

  被点名的每条线都用被拒动作的落点规则降一档：落在下一档内的相同相对位置，第 1 档的线落进第 −1 档，
  已在最底一档的线落到下限，两个轴的挪法与被拒的动作相同。goodwill 和 bond 不从这次降幅里减任何东西。它的 `pending_deltas` 清零；没被点名的线，轴和余额都保持不变。
  它按时间衰减和端点刷新之后的快照计算（用部署的 affinity 调参值），在行锁内、与结算这次选择的同一个事务里完成，
  所以结算回滚时不会留下降档。用文字打出的回答（`ignored`）和过期，不论哪种选择都不降档。
- **它的事件行。** 每次降档写一行自己类型的非回合事件，`event_type = 'life_choice'`。
  `deltas` 与 `effective_deltas` 的数字相同，因为降档就是全部的原始变化；`label_changes`、
  `effective_line_deltas` 和前后两份状态快照记录档位的移动。`context` 里有 `life_choice`（`accept` | `decline`）
  和 `choice_id`。接受从不降档，所以这一行带的是 `decline`；`accept` 只出现在已退役的 `ask_for_space` 存量行上。
  这一行没有 `user_message_id`。逐轮 delta 路由
  `GET /bff/v1/comp/affinity/{session_id}/event` 从不返回它，和 `time_decay` 一样，它也不算被判官评过的回合。
  回答挪动了关系状态时，另写一行自己的 `relationship` 事件（见[事件行](#事件行)）。
- **冷战减半。** 这个 session 的[冷战](#冷战)进行期间，四个线轴上每一个为正的已提交增量，在应用前减半，收口、被拒动作的结论、demo 会话里评过的回合和约会结算都是如此。
  负增量全额应用，`warmth` 与 `patience` 照常从回合后的线值重新派生。被削掉的部分就没了：不会存进门的余额里。
  冷战开始时什么都不降。读的是 session 好感度行上存着的冷战标记；读取失败时按全速提交。
  被减半的回合，事件行带 `context.growth_scale`（`0.5`），全速时没有这个键，它的 `effective_deltas` 显示的是减半后的值。

### 约会

一场[约会](activities.zh.md)在结算时只评一次，它的结论以一次写入落到发出邀约的那个 session 上。约会回合也写在那个
session 的行上，记为跳过的评估（见[上文](#不移动的回合)）；约会中被拒的动作照样让对应的线降档。

- **加权的结论。** 约会判官返回的结论，形状和两条线都收口的回合一样：每个线轴一个档位，每个端点一个等级。它只走一次写入管线
  （`grade_weighted`），从时间衰减之后的存储状态开始，没有规则微调，抵 `weight` 个回合：

  ```
  weight = min(turns, cap) × AFFINITY_ACTIVITY_TURN_SHARE
  ```

  `turns` 是约会里有效回合的数目，`cap` 按约会时长取 `AFFINITY_ACTIVITY_TURN_CAP_SHORT` 或
  `AFFINITY_ACTIVITY_TURN_CAP_MID`（见[调参旋钮](#调参旋钮)）。每个轴的原始分、真实分和评估出的跨线惩罚都在阈值门之前乘 `weight`，上次收口之后存着的微调随它一起过门；
  档位衰减、`AFFINITY_NEG_FACTOR`、demo 加成、clamp 和冷战减半都和回合上一样。结论解析成功时，等级覆写存储的等级，两个端点重新派生。
- **一档上限。** 之后每条线相对写入前的位置最多挪一档：往上最多到上一档内的相同相对位置（被拒动作落点规则的镜像），
  往下最多到下一档内的相同相对位置。越过上限的线，两个轴沿各自的增量按同一个比例拉回，让这条线正好落在上限上。
  跨过 `0` 的那一档是第 1 档与第 −1 档之间；已在最底一档的线最多掉到下限，第 5 档的线由 clamp 限住。被上限削掉的部分就没了：被限住的线的 `pending_deltas` 清零。
- **窗口。** 结算不收任何窗口，也不计数：约会前后的回合在同一个窗口里。
- **它的事件行。** 一行非回合类型的事件，`event_type = 'activity'`，没有 `user_message_id`。`context` 带 `activity_id`、`turns`、
  `weight`、判官的 `reason` 和 `capped`（被上限限住的线，没有时不带），旁边是常规的审计键。delta 路由从不返回它，它不算生活选择触发里
  被判官评过的回合，它的 `reason` 也不进 `[emotional_context]`。

## 基础对派生细节

每个常数都有锚点：

- **枢轴 `0.35` = 档 2 上界**（同一个常量）：对侧线爬进档 3 的那一刻，加成
  转正。`0.35`/`0.65` 同时也是判官输入分带与 patience 分带的切点。
- **`B(1) = 1.5`** 使 `⅔ × 1.5 = 1.0`：判官满档 × 对线满值恰好封顶。它是一个
  结构性承诺，因此做成代码常量，不开旋钮。
- **托底 `φ = 0.2`**（`AFFINITY_FLOOR_RATIO`）：档 1 的裁定按 `φ·对线值`
  托底。深关系冷场一轮仍留余温（对线 `0.9` 时为 `0.18`），陌生人读作接近
  `0`。由于 `φ·x ≤ 0.2 < 0.244 = ⅓·B(0)`，托底只会作用于档 1，永远碰不到
  非冷淡的裁定。

`decay = 1`、对线在 `0` 及以上时的可达域：档 1 → `[0.0, 0.2]`（随对线连续），档 2 →
`[0.244, 0.5]`，档 3 → `[0.487, 1.0]`。档位决定所在大区间，对线值决定区间
内的具体位置。对线在 `0` 以下时，同一条加成线把它压得更低：档 1 读作 `0`（`φ·对线值` 为负，永远不胜出）；
对线在 chemistry 下限时，档 2、档 3 的 `warmth` 读作 `0.154` / `0.308`，对线在 bond 下限时，`patience` 读作 `0.085` / `0.169`。

逐回合 delta 照常存在：`effective_deltas.warmth` / `.patience` 是派生式跨
回合的 `after − before`，以衰减后快照为基准，缺席造成的落差不会记到回合
头上。

## 档位与标签

档位编号没有 0：线在 `0` 时处于第 1 档。`0` 以上每条线五档，分数间隔逐档变宽（每一步更贵），顶端是狭窄的第 5 档；
`0` 以下的切点与之对称，bond 有三档，chemistry 有两档：

| Tier | Score range | Gap |
|------|-----------|-----|
| −3 | [−0.62, −0.35) | 0.27 |
| −2 | [−0.35, −0.15) | 0.20 |
| −1 | [−0.15, 0.00) | 0.15 |
| 1 | [0.00, 0.15) | 0.15 |
| 2 | [0.15, 0.35) | 0.20 |
| 3 | [0.35, 0.62) | 0.27 |
| 4 | [0.62, 0.90) | 0.28 |
| 5 | [0.90, 1.00] | 0.10 |

两条线的下限封住各自最底的一档：bond 的 `−0.62` 在第 −3 档，chemistry 的 `−0.35` 在第 −2 档，所以 chemistry 永远读不到第 −3 档。

分数原样对外提供，没有显示曲线；「前期容易、顶端磨人」的节奏是真实的，因为
写侧档位衰减按线自身档位压制正向增益。

标签表：两套独立的标签，每线一套（序列化 snake_case）：

- **Bond**：`hatred`（第 −3 档）/ `dislike`（第 −2 档）/ `acquaintance`（第 −1 档与第 1 档）/ `friend` / `close_friend` / `confidant` /
  `soulmate`
- **Chemistry**：`resentment`（第 −2 档）/ `spark`（第 −1 档与第 1 档）/ `flirtation` / `crush` / `lover` / `beloved`

`0` 以下的三个标签是 恨（`hatred`）、讨厌（`dislike`）和 怨（`resentment`）。第 −1 档没有自己的名字：它是缓冲，
凡是说到这一对的地方都把它读作第 1 档。

档位序号带符号落库（`bond_tier` / `chem_tier` 两列），调不到引擎的 SQL 消费者也能
拿到权威档位；阈值只定义在一处：`signed_tier` 及其与 `tier_index` 共用的零以上那段，加一档就是
改它们加一次回填。

**带符号的档位与按第 1 档读的档位。** 落库和对外返回的是带符号的档位。按档位序号分支的读取方都把第 1 档以下读作第 1 档（`tier_index`）：
「第 N 档及以上」这种门槛（她的请求、语气、约会、穿着阶梯）、写入管线的档位衰减、intimacy 档、召回门控和各语气的那一行。
标签、[组合关系](#组合关系)、语音那一行（见 [`[relationship]`](#relationship)）和关系纪事会区分 `0` 以下的档位。

**关系纪事。** 一条线第一次达到 `acquaintance` 或 `spark` 之上的标签时，写一行 `tier_reached`（见 [memory-layers.zh.md](memory-layers.zh.md#纪事)）。
`dislike`、`hatred` 和 `resentment` 不写，线爬回 `acquaintance` 或 `spark` 时也不写；线下降时，照样撤回它掉到之下的那些标签的新行。

逐回合的档位迁移记在事件行的 `label_changes` JSONB 上：
`{bond: {from, to}, chemistry: {from, to}}`，两条线的标签都没动时为 `NULL`。在第 1 档和第 −1 档之间挪动不换标签，这里什么都不写；
`state_after` 里带符号的档位会显示它。

## 关系状态

两条线说的是这一对有多近，说不出他们对彼此是什么。两样东西叠在线之上，都不会反过来影响各轴、档位或写入管线，只有一处例外，即被接受的分手（见[分手的代价](#分手的代价)）：

- **关系状态**：这一对说定了是什么关系，按 session 存储，只由被回答的请求挪动；任何状态之上都可以叠一层**冷战**。
- **组合关系**：给这一对的 bond 档 × chemistry 档起的名字，现算，不存，只有她的提示词读它。状态是 `ex` 时，名字改从[前任关系](#前任关系)里取。

同一用户的两个角色之间也可以有这两样，用的是同一套档位和转移：见[角色之间的关系](world-system.zh.md#角色之间的关系)。

### 状态

八种状态，每个 session 一种。中文说法就是判官 `[关系]` 一行读到的字样（它从不写出 `none`）；提示词的状态行也用它，两个分性别的称呼除外（见 [`[relationship]`](#relationship)）。

| 状态 | 说法 | 可分手 |
|---|---|---|
| `none` | 未确定 | 否 |
| `dating` | 伴侣 | 是 |
| `partner` | 伙伴 | 是 |
| `peer` | 同事 | 否 |
| `fwb` | 床伴 | 是 |
| `situationship` | 同事，私下在交往 | 是 |
| `engaged` | 已订婚 | 是 |
| `ex` | 前任 | 否 |

每个 session 都从 `none` 开始，离开之后不再回到它。`engaged` 是最高的状态。*可分手*的状态是分手能结束的状态。

### 迁移

挪动状态的只有四种请求：她的 `confess` 和 `partner_up`，以及她和用户都能提出的 `propose` 与 `break_up`
（见[生活选择](life-events-needs.zh.md#浪漫选择)与[用户的动作](api-reference.zh.md#post-compchatsession_idmessagestream)）。

| 从 | 发生了什么 | 到 |
|---|---|---|
| `none`、`ex` | `confess` 被接受 | `dating` |
| `partner` | `confess` 被接受 | `fwb` |
| `peer` | `confess` 被接受 | `situationship` |
| `none`、`ex`、`peer` | `partner_up` 被接受 | `partner` |
| `none`、`ex`、`peer` | `partner_up` 被拒绝 | `peer` |
| `dating`、`fwb`、`situationship` | `propose` 被接受 | `engaged` |
| 任一可分手的状态 | `break_up` 被接受 | `ex`，冷战结束，chemistry 落进第 −1 档 |
| 任一可分手的状态 | `break_up` 被拒绝 | 不变；没有冷战时开始冷战 |

被拒绝的 `confess` 或 `propose` 保持状态不变。每种请求只从它那几行里的状态提出：别的状态下她不提，用户在别的状态下提出的
`propose` 或 `break_up` 在判官之前就被拒绝，什么都不发生。已经到达的状态，不会因为调用方的 scope 变了而撤回。

挪动在结算这次请求的事务里、在好感度行的锁下写入：她的请求在生活选择路由回答时写入，状态已经变成这种请求不会从中提出的状态时，
路由返回 `409`，什么都不写；用户的动作在它的回答落库时写入，落在这一轮的 session 上（约会里是发出邀约的那个 session）。
状态或冷战每变一次，写一行 `relationship` 事件（见[事件行](#事件行)）。

### 分手的代价

被接受的分手把状态从可分手的状态挪到 `ex`，同一次写入还让 chemistry 线落进第 −1 档。挪动状态的变化里，只有它会动线。两条路都走这一步：她提出的 `break_up` 被用户接受，以及用户的 `break_up` 被判官接受，判官调用失败的那一轮也算。

- **Chemistry。** chemistry 分数在 `0` 及以上时，`intimacy` 和 `tension` 都设为 `−0.075`，即第 −1 档的正中。分数已经在 `0` 以下的保持原样：分手从不把它抬高。
- **不动的。** Bond，以及判官给基础对的两个档（`warmth_grade`、`patience_grade`）。`warmth` 和 `patience` 照常从线重新推算，所以 `warmth` 跟着 chemistry 往下走。
- **门的余额。** chemistry 的 `pending_deltas` 清零，和降档时一样；bond 的不动。
- **先衰减。** 时间衰减和端点刷新在取 `state_before` 快照之前完成，和生活选择的降档一样，所以记下的数字只是分手本身。
- **它的事件行。** 记录状态变为 `ex` 的那一行 `relationship` 带着这份代价：数字相同的 `deltas` 与 `effective_deltas`（没有跑判官）、`effective_line_deltas`、`label_changes` 和前后两份状态快照（见[事件行](#事件行)）。不另写第二行。分手时 chemistry 已在 `0` 以下的，写的是同样的一行，只是 chemistry 没有变化。
- **日记。** 这次下降越过的标签，它们 24 小时内写下的 `tier_reached` 行被收回，和任何一次下降一样。
- **进行中的亲密事件** 在 chemistry 的档位确实下降时结束（见[被拒绝的动作](#被拒绝的动作)）；原本在第 1 档或 `0` 以下的线不算下降。
- **BYOC。** 那里状态不挪动，所以什么都不降。

读档位的地方都把第 −1 档读作第 1 档，所以分手之后，chemistry 的每道门槛、每个阶梯和标签读到的都是最低一级。处在 `ex` 时，她的 `confess` 仍然要 chemistry 领先并且到第 3 档（见[浪漫选择](life-events-needs.zh.md#浪漫选择)），所以回到 `dating` 要把整段路重新走一遍。`partner` 分手付的是同样的代价，chemistry 本来就在第 1 档的一对也一样。被拒绝的分手哪条线都不动。

### 冷战

冷战是叠在状态上的一个标记（`cold_war_since`）；冷战结束，底下的状态原样露出来。

- **开始：** 一个被判官评过的 1:1 文字回合之后，该 session 从连续起算点之后被判官评过的回合里，最新三个全是判官的最低耐心档，
  或最新七个里至少五个是；此外，分手被拒绝时也开始。不读档位差距、相容与否或关系状态。
- **结束：** 起算点之后最新三个被判官评过的回合（角色卡 `avoidant` 为 `true` 的角色是四个，为 `false` 的是两个；见[她的依恋类型](life-events-needs.zh.md#她的依恋类型)），耐心档全都高于最低档；此外，分手被接受时也结束。
- **读的档** 是判官自己的档（`patience_grade`，`1..=3`，读自每个被判官评过的回合的 `state_after`；快照里没有它的回合读作 `2`），
  不是推算出的 `patience`：后者是档位乘上 bond 线的加成，bond 低时就算最高档也到不了 `0.5`，拿它设门槛，可能把一段新关系永远困在冷战里。
- **起算点** 取该 session 最新一次生活选择（它的请求、它的回答）和最新一行 `relationship` 事件里较晚的那个，所以冷战的每一次开始与结束、
  每一次状态变化，都会开启新的连续。
- **冷战期间** 她照常回复，只是冷淡：`[relationship]` 会写明；[`tones.mean`](model-config.zh.md#tones--聊天语气仅限-chat-任务) 大于 0 时，不带用户动作的文字回合用 `mean` 语气来写。四个线轴上为正的已提交增量一律减半（见[上文](#生活选择的降档与冷战减半)）。
  她不提任何暖向的请求（`confess`、`partner_up`、`propose`、上床或一起睡、`bathe_together`、`body_wash_together`、`hot_tub_together`、`travel_together`、`formal_dinner`、`eat_together`）；处在可分手的状态时，她可以提出分手。
- **她会说出来：** 由连续触发的冷战开始时，她发一条主动消息，用 engine 默认的 scope 生成，不带选择行，`metadata.proactive = 'cold_war'`。标记先落库：
  消息生成失败或为空，冷战照样开着，她什么都不说。分手被拒绝而开始的冷战没有单独的消息，冷战结束也不写消息。

只有 genome 角色的 1:1 文字 session 才有冷战；待回答的请求或进行中的约会都挡不住它。规则和舞台提示见
[life-events-needs.zh.md](life-events-needs.zh.md#冷战)。

### BYOC session

[BYOC](byoc.zh.md) session 不在关系状态之内：永远是 `none`，没有冷战。她的请求在那里从不触发；用户的 `propose`
和任何动作一样交给判官，什么都不挪动；用户的 `break_up` 在判官之前就被拒绝，什么都不发生。

### 组合关系

给这一对的两个档位起的名字，每格一个。两条线的第 −1 档都读作第 1 档，`(1, 1)` 那一格为 `null`。名字是真实的提示词字符串，逐字引用；键是 API 返回的值：

| bond \ chemistry | −2 | 1（及 −1） | 2 | 3 | 4 | 5 |
|---|---|---|---|---|---|---|
| **−3** | 怨偶 `estranged_couple` | 宿敌 `arch_enemies` | 危情宿敌 `dangerous_rivals` | 情蛊宿敌 `love_hexed_enemies` | 孽侣 `tormented_lovers` | 生死冤家 `life_and_death_foes` |
| **−2** | 嫌怨之交 `rift_marred_pair` | 话不投机之人 `incompatible_company` | 打情骂俏之人 `bantering_mock_foes` | 天生克星 `fated_nemeses` | 欢喜冤家 `bickering_sweethearts` | 老冤家 `lifelong_exasperating_loves` |
| **1**（及 −1） | 一面之怨 `one_meeting_grudge` | 无 | 眉来眼去的人 `flirtatious_stranger` | 让你上头的陌生人 `heady_stranger` | 露水情人 `fling` | 一见倾心的人 `love_at_first_sight` |
| **2** | 薄怨之友 `piqued_friends` | 普通朋友 `casual_friend` | 暧昧搭子 `flirtatious_buddy` | 心头好 `cherished_crush` | 干柴烈火之人 `fast_burning_lover` | 神魂颠倒之人 `dizzying_blind_love` |
| **3** | 怀怨故交 `resentful_close_friends` | 死党 `best_buddy` | 友达以上 `more_than_friends` | 恋人未满 `almost_lovers` | 两情相悦的人 `fond_close_sweetheart` | 难分难舍的人 `inseparable` |
| **4** | 耿耿于怀的知己 `brooding_confidants` | 知音 `kindred_spirit` | 心照不宣的知己 `knowing_confidant` | 暗生情愫的知己 `smitten_confidant` | 知心爱人 `heart_lover` | 挚爱 `beloved` |
| **5** | 意难平的灵魂至交 `aching_kindred_souls` | 莫逆之交 `lifelong_kindred_spirit` | 动了心的灵魂之交 `stirred_kindred` | 柏拉图式的爱人 `platonic_love` | 灵犀恋人 `destined_lover` | 命中注定的人 `destined` |

名字里不用状态词（伴侣、伙伴、同事、前任、未婚、床伴）。组合关系不作任何门槛：没有事件、生活选择或动作读它。

- **提示词里**，这一轮 `affinity_scope` 不浪漫相容的一对，不管 chemistry 多高，都取 chemistry 第 1 列的名字（宿敌、话不投机之人、普通朋友、死党、知音、莫逆之交；bond 第 1 档没有）：它 `0` 以下的 chemistry 在那里从不被点名，`0` 以下的 bond 会。
- **API 里**，`composed_relation` 是真实档位那一格的键，不套用相容与否。快照不带 scope，调用方自己知道有没有把这一对标为相容。

### 前任关系

状态是 `ex` 时，这一对的名字不从组合关系里取，而从它自己的一张表里取。行是 bond 档，分三段；列是 chemistry 档，分四段；两条线的第 −1 档都读作第 1 档，每一格都有名字。名字是真实的提示词字符串，逐字引用；键是 API 返回的值：

| bond \ chemistry | −2 | 1（及 −1） | 2–3 | 4–5 |
|---|---|---|---|---|
| **−3、−2** | 恩断义绝之人 `severed_ex` | 形同陌路之人 `estranged_ex` | 孽缘未了之人 `ill_fated_ex` | 相爱相杀的旧人 `love_hate_ex` |
| **1、2**（及 −1） | 不欢而散的旧人 `bitter_ex` | 一别两宽的故人 `parted_ex` | 藕断丝连的旧人 `lingering_ex` | 旧情复燃的人 `rekindled_ex` |
| **3、4、5** | 剪不断理还乱的故人 `entangled_ex` | 好聚好散的老友 `amicable_ex` | 余情未了的故人 `tender_ex` | 只差破镜重圆的人 `mending_ex` |

名字里不用状态词，前任关系也和组合关系一样不作任何门槛。其余状态读的都是组合关系。

- **提示词里**，`[relationship]` 段落的组合关系行写的是前任关系的名字，接在状态行 `你是用户的前任` 之后。这一轮 `affinity_scope` 不浪漫相容的一对，不管 chemistry 多高，都取 chemistry 第 1 列的名字（形同陌路之人、一别两宽的故人、好聚好散的老友）。判官的 `[关系]` 一行仍写 前任，不读名字。
- **API 里**，`relationship_status` 是 `ex` 时，`composed_relation` 是前任关系的键，按落库的两个带符号档位取，在那里从不为 `null`；不套用相容与否。

### `[relationship]`

文字聊天提示词的 `[relationship]` 段落说用户对她来说是谁，最多四行，每行只在有话可说时出现：

```
[relationship]
你是用户的未婚妻
论感情，你们现在是知心爱人
你们正在冷战
```

刚分手的前任：

```
[relationship]
你是用户的前任
论感情，你们现在是一别两宽的故人
你们在一起过，已经分手：那段日子你都记得，如今你把对方当旧人相处，分寸由你此刻的心意定
```

- **状态行**，状态不是 `none` 时：`你是用户的{称呼}`。`dating` 读作 女朋友 或 男朋友，`engaged` 读作 未婚妻 或 未婚夫，
  按角色的 `art_metadata.gender`（`female` / `male`；其他值或没有时用 伴侣 和 订婚对象）；其余状态读上表的说法。
- **组合关系行**，有组合关系时（不相容的一对取 chemistry 第 1 列的名字）：前面有状态行时是 `论感情，你们现在是{名字}`；没有时是 `你是用户的{名字}`，
  所在那一格有一条线在第 −2 档或更低时是 `你和用户目前的关系是{名字}`。状态是 `ex` 时，名字是[前任关系](#前任关系)，每一格都有，所以前任总有这一行。
- **相处行**，只在状态是 `ex` 时出现，写她怎么和前任相处：`你们在一起过，已经分手：那段日子你都记得，如今你把对方当旧人相处，分寸由你此刻的心意定`。
- **冷战行**，冷战期间：`你们正在冷战`。

几行都没有时，这一段是基础对的四象限名词（见[上文](#基础对warmth-与-patience)），照四象限的 scope 门槛。
这几行是对这一对已经下了的结论，不是左右回复的某个轴，所以 `affinity_scope` 的单个轴不管它们；只有没有好感度行或 scope 为空时才省略这一段。
群聊发言人的提示词带同一段，从该成员的 1:1 会话读取。带这一段的每个提示词都带着前任的那几行：1:1 回复、群聊发言人的回合、她主动发的消息，以及渲染这一段的各语气提示词。语音提示词和群聊导演不读关系状态，仍用各自的档位标签行。

语音提示词的关系行每个标签一句英文，第 −1 档按第 1 档说。`0` 以下的三个标签读作：

| 标签 | 句子 |
|---|---|
| `dislike` | You two do not get along; keep your tone cool, curt, and noticeably short on patience. |
| `hatred` | You two harbor deep hostility toward each other; speak with cold contempt, a cutting edge, and no patience for niceties. |
| `resentment` | Whatever romantic feeling once existed between you has turned sour, leaving an unsettled knot. Speak with a cool, faintly bitter undertone — prickly around tenderness, yet restrained rather than explosive. |

## Goodwill

goodwill 是她怎么看用户这个人：从对方怎么待她，读出对方的为人。两条线说的是这一对走到了哪一步；goodwill 独立于它们，也独立于关系状态。它每段关系（即每个 session，和六轴一样）一份，所以每个角色对同一个用户各有各的看法；取值在 `−1..=1`，从 `0` 开始。它没有自己的判官，由 affinity 判官给的端点档位挪动。它改变的是概率，它的数值不写进任何提示词、任何合成器输入，也不写进回复的文字；角色卡的 [phase](eros-character/eros-character-v2.0.md#phases) 可以因为它而把作者写的文字放进她的回复提示词。

### goodwill 怎么动

每一次提交的好感度评估，按判官这一轮读到的端点档位挪动它：

```
step = 0
若 warmth 档 == 3：  step += 0.01      （STEP_UP）
若 patience 档 == 1：step -= 0.05      （STEP_DOWN）
goodwill = clamp(goodwill + step, −1, 1)
```

- 一次冷淡或被冒犯的回合，抵得上五次热络的回合。最常见的档 2 不动它，warmth 档 1 和 patience 档 3 也不动。
- 它读的是判官的档位，不是派生出来的 `warmth`、`patience`：那两个值折进了它要独立于其外的两条线，而大多数回合判的档 2，派生出的 patience 最多 `0.5`，在它上面切一刀，普通的对话就会一路往下掉。
- 判官没给的档位不动它；跳过或失败的评估不动它，约会里的回合也是。
- 一场[约会的结算](#约会)算一步，用约会判官给的档位。
- 别的都不动它：没有时间衰减，关系状态变了也不归零；被拒动作的降档、生活选择的降档、分手的代价和 ghost 都不动它。带了被拒动作的回合，照样按判官评出的档位走一步。

这一步和本轮各轴在同一次行锁写入里完成（`write_graded`，`persist_windowed_turn`、`persist_with_event` 和约会结算共用）。

### goodwill 改变什么

四种掷骰，以及下面列表里另外说明的几处。这四种都是 engine 在判官之前掷的 `[0, 1)` 均匀数，彼此独立，读的是回合开始时的 goodwill（`g`）。`g = 0` 时一种都不起作用，除非用户的 [fame](#fame) 或 bond 让动作那一掷动起来。它们只在 1:1 聊天回合上掷：群聊、语音、她自己发的消息和她的生活选择上都不掷；生活选择里有两种读 goodwill，各有单独的一掷：她提议让一起洗的澡更进一步，和她为了出气约上床（见下）。

| | 何时 | 概率 | 结果 |
|---|---|---|---|
| 接受动作 | `g > 0`，规则没拒、[喜好掷骰](life-events-needs.zh.md#她爱什么不爱什么)也交给判官的动作 | `0.3 × g`（`ACCEPT_SCALE`） | 判官之前就接受 |
| 拒绝动作 | `g < 0`，同样的动作 | `0.3 × (−g)`（`REFUSE_SCALE`） | 判官之前就拒绝 |
| 离线时回复 | `g > 0`，她的前景事件离线、ghosting 打开时的文字轮次（不带动作、不强制出图） | `0.5 × g`（`OFFLINE_REPLY_SCALE`） | 这一轮跳过离线 ghost，按正常轮次走 |
| ghost | `g < 0`，ghosting 打开、不在约会里、她不欠回复且硬安全保护允许的文字轮次 | `0.3 × (−g)`（`GHOST_SCALE`） | 这一轮不经判官就 ghost |

- **动作。** 每个会走到判官的动作都掷：一起做的动作和各种手势都算，`bluff`、`threaten`、`trick`（接受即她上当）也算，激情类动作在相容门槛之后也算，`date` 邀约也算。`break_up` 和 `propose` 从不掷，只由判官决定。既不是加成的回合（见下）、也不是 `sex_together` 的动作，表里两行动作合成一掷，读 goodwill 和用户的 fame 之和 `0.3 × g + 0.3 × fame`；表里写的是 fame 为 `0` 时的情形（见 [fame](#fame)）。掷出的结果和喜好掷骰的一样就是生效的回应，不再问判官；拒绝的代价就是这个动作被拒的代价（见[被拒绝的动作](#被拒绝的动作)）。affinity 判官照样给这一轮打分，所以这一轮的档位照常挪动 goodwill。
- **加成的回合。** 有两类动作回合，为正的 goodwill 在接受上按两倍算，即 `0.6 × g`（`LIFTED_ACCEPT_SCALE`）：一类是 `fkk` 确实让这一对脱了衣服的回合（见[一起做的动作的分组](life-events-needs.zh.md#一起做的动作的分组)），另一类是性向相容的一对发来的不戴套的 `sex_together`（见[激情组](life-events-needs.zh.md#激情组)）。后一类还要加上 bond 的部分，不看 goodwill 的正负：bond 第 3、4、5 档各加 `0.1`、`0.2`、`0.3`，所以 goodwill 为 `1`、bond 在第 5 档时，走到这一掷的请求十次里九次被它接受。goodwill 低于 `0` 而 bond 有加成时，同一掷定两头：低于 bond 那部分的接受，再往上 `0.3 × (−g)` 的那一段拒绝。对这一对什么都不改变的 `fkk` 不算加成（天然组的动作、裸奔、不相容的一对发来的半脱类动作、任何 `sex_together`），不相容的一对带 `ignore_orientation` 发来的 `sex_together` 也不算。一个回合只加成一次。加成的回合那一掷只读 goodwill，不读 fame；其余的 `sex_together` 也一样，只有一个例外（见下一条）。
- **她的周期与 `sex_together`。** 有两种回合，她的[周期](life-events-needs.zh.md#她的周期)会改变这一掷，不论有没有加成。经期里不戴套的请求只会接受，概率是上面的接受概率再加 `0.3 × max(fame, 0)`；低于 `0` 的 `g` 或 fame 什么都不拒绝，其余交给判官。[她的排卵日](life-events-needs.zh.md#她的排卵日)里，戴不戴套都一样，接受概率是上面的三倍，最多为 `1`；`g` 低于 `0` 时的拒绝仍在它之上占原来的那一段，以 `1` 为限，不读 fame。
- **角色卡对不戴套的拒绝。** 同样的请求上，为正的 goodwill 和第 4、5 档的 bond 会降低喜好掷骰对处女或不爱冒险的角色判拒绝的概率（见[激情组](life-events-needs.zh.md#激情组)）。
- **被拒的代价。** 为正的 goodwill 最多减掉被拒动作一半的降幅（见[被拒绝的动作](#被拒绝的动作)）。
- **离线。** 跳过离线 ghost 的那一轮照常走到回复，不再按分数掷沉默（见 [ghost-mechanics.zh.md](ghost-mechanics.zh.md#engine-强制的-ghost)）。她的离线事件仍在她的上下文里，所以她以正在忙的口吻回复（见[离线类](life-events-needs.zh.md#离线类)）。
- **ghost。** 她欠回复的轮次从不掷：在回答她待答请求的一轮，要讲一段离线、一次分开的结束、一场虚惊或刚结束的约会的一轮，以及 goodwill 刚让它越过离线 ghost 的一轮。这次 ghost 是她自己的选择，所以和 PDE 的 ghost 一样处理：用户那一行标记为已 ghost 并带回执，`record_ghost` 计入它（`ghost_streak`、`total_ghosts`、`last_ghost_at`），硬安全保护对它和之后 PDE 自己的 ghost 都生效（见 [ghost-mechanics.zh.md](ghost-mechanics.zh.md#因-goodwill-而-ghost)）。
- **她提议更进一步。** 用户答应她的 `bathe_together` 写下的淋浴或泡澡期间，她可能提出 `body_wash_together` 或 `hot_tub_together`。`g` 高于 `0` 时，它就是那次洗澡的一掷允许提议的概率；在 `0` 及以下从不允许。这不是上面四种掷骰之一：每次洗澡只有一掷，由那次洗澡事件的 id 定下，在洗澡进行期间每个被判官评过的回合之后检查，读的是这一回合留下的 goodwill（见[她提议更进一步](life-events-needs.zh.md#她提议更进一步)）。
- **为了出气约上床。** 有事让她不痛快时，她可能会约用户上床。概率是四分之一，加上 `g`（高于 `0` 时）和 bond 从被拒的降档里减掉的那一份（见[被拒绝的动作](#被拒绝的动作)）。每个起因只掷一次，不是上面四种掷骰之一（见[出气](life-events-needs.zh.md#出气)）。
- **观念按概率显示。** 部署配置了 [`[tasks.view_extraction.injection]`](insights.zh.md#聊天-prompt) 时，`g` 高于 `0` 会提高一行观念显示的概率。这也不是上面四种掷骰之一：每行各掷一次，文字回复每次都掷，群聊和她自己发的消息也一样，语音整通电话只掷一次。

判官从来看不到 goodwill，只知道某次掷骰定下的结果。决策审计会记下它（`companion_decision_events.inputs.goodwill`；有掷骰作用于这一轮时另有 `goodwill_roll`：`accept`、`refuse` 或 `offline_reply`；动作掷骰带加成、或被她的周期改变的回合另有 `accept_chance`，即它接受的概率；喜好掷骰被软化的回合另有 `refuse_chance`，即它拒绝的概率）。八个常量在 `eros-engine-core/src/goodwill.rs` 里，不是旋钮。

## Fame

fame 是用户的动作被接受得怎样：他向角色提的请求，是被答应还是被回绝。它每个用户一份，和他聊的每个角色共用，取值在 `−1..=1`，从 `0` 开始。goodwill 每段关系一份，由 affinity 判官的档位挪动；fame 属于用户本人，由他的动作得到的回答挪动。它没有自己的判官，也不随时间衰减；删掉一个 session 或一个角色，它原样不动。它只改变一掷的概率，部署这样设置时也改变[共享记忆显示](memory-layers.zh.md#召回)的概率；它的数值不写进任何提示词、任何合成器输入，也不写进回复的文字；角色卡的 [phase](eros-character/eros-character-v2.0.md#phases) 可以因为它而把作者写的文字放进她的回复提示词。

### fame 怎么动

用户动作的回答存到他那条消息的行上（`metadata.action.response`）时，fame 才动，也只在这时动，挪动的量是这个回答的值：

| 回答 | 值 |
|---|---|
| `refuse` | `−0.01`（`REFUSE_VALUE`） |
| `accept`，第 1 档 | `+0.01`（`ACCEPT_TIER_1`） |
| `accept`，第 2 档 | `+0.02`（`ACCEPT_TIER_2`） |
| `accept`，第 3 档 | `+0.03`（`ACCEPT_TIER_3`） |

```
fame = clamp(fame + 值, −1, 1)
```

接受算哪一档，看动作：

- **第 3 档：** 带[激情属性](life-events-needs.zh.md#激情属性)的手势（`french_kiss`、`tease`、`lick`、`touch`、`ask_massage`），以及激情组：`body_wash_together`、`hot_tub_together` 和激情组款式的 `ask_wear`（`lingerie`、`sexy_pajamas`）。`sex_together` 不在其中（见下）。
- **第 2 档：** `kiss`、`hug`、`hug_from_behind`、`strip`、`ask_strip`、`fall_asleep_together`，以及天然组的每个动作：天然组的一起做的动作（`shower_together` 和 `bath_together` 在内），和天然组款式的 `ask_wear`（`underwear`、`towel`、`leaves`、`leaf`、`foam`、`naked_apron`）。
- **第 1 档：** 其余所有：`give`、`gift`、`date`、`custom`、`photo`、`pat`、`wink`、`blink`、`ask_dancing`、`ask_wear_accessory`、`propose`、`bluff`、`threaten`、`trick`、`challenge`、`bet`、`play_mahjong`、`play_poker`、`challenge_cooking`，一般组、刺激组、户外组里除 `fall_asleep_together` 以外的每个一起做的动作，以及其余款式或不带款式的 `ask_wear`。
- **不看动作：** 被接受的 `sex_together`，戴套与否都一样，以及被接受的[加成的回合](#goodwill-改变什么)，都只加第 1 档的值。

`tip` 和 `break_up` 不动 fame，接受和拒绝都一样。其余每个动作：

- **存下的拒绝都算**，不管是谁拒的：判官之前的规则（她的世界、她的经期、她的关系状态、这一对的相容门槛、give 的习惯掷骰）、[喜好掷骰](life-events-needs.zh.md#她爱什么不爱什么)、下面那一掷，或者判官。不降任何线的拒绝（被拒的 `propose` 或 `bluff`、她的世界判的拒绝）照样扣 `0.01`，也没有什么能减免它：goodwill 和 bond 减掉的只是线上的降幅。
- **以存下的回答为准。** 没人拒绝的动作按接受存下，也按接受加：判官没给回答的、判官调用失败的、部署没有判官的都是。被接受的 `date` 按接受存下并挪动 fame，不管约会开没开成。
- **只算一次。** 挪动的量是这次存下的回答的值，减去这一行原来那个回答的值（原来没有回答时为 `0`）。被重新驱动的回合存下同样的回答，不动 fame；回答翻了，按两者之差挪动。没有存下回答的回合（比如出错结束的）不动 fame。

挪动写在存回答的同一个事务里，第一次挪动时建出用户那一行（见 [user_metadata 表](#user_metadata-表)）。已被抹除的用户不建行，也不挪动。

### fame 改变什么

一掷，部署设置了 [`recall_chance`](memory-layers.zh.md#召回) 时另加召回的共享记忆显示的概率。这一掷就是 goodwill 表里动作那两行说的那一掷（见 [goodwill 改变什么](#goodwill-改变什么)），由 engine 在判官之前掷，对象是规则没拒、喜好掷骰也交给判官的动作。既不是加成的回合、也不是 `sex_together` 的动作，这一掷读 goodwill 与 fame 之和，所以一方可以抵掉另一方：

```
net = 0.3 × g + 0.3 × f     （ACCEPT_SCALE 或 REFUSE_SCALE，fame::SCALE）
net > 0：以 net 的概率在判官之前接受
net < 0：以 |net| 的概率在判官之前拒绝
net = 0：由判官决定
```

`g` 是这个 session 的 goodwill，`f` 是用户的 fame，都是回合开始时读到的值；由一个 `[0, 1)` 均匀数定下。`f = 0` 时它就是原样的 goodwill 那一掷。

| goodwill | fame | 判官之前 |
|---|---|---|
| `0.5` | `0` | 15% 接受 |
| `0` | `0.5` | 15% 接受 |
| `0.5` | `0.5` | 30% 接受 |
| `1` | `1` | 60% 接受 |
| `1` | `−1` | 不掷出结果：由判官决定 |
| `−0.5` | `0.2` | 9% 拒绝 |
| `−1` | `−1` | 60% 拒绝 |

- **加成的回合与 `sex_together`。** 加成的回合和任何 `sex_together` 都不读 fame：它们那一掷只读 goodwill，照 [goodwill 改变什么](#goodwill-改变什么)里写的掷，加成的接受在内。唯一的例外是她经期里不戴套的 `sex_together`：接受概率再加 `0.3 × max(f, 0)`，低于 `0` 的 `f` 不起作用。它们的回答都照样挪动 fame。
- **`break_up` 和 `propose`** 从不掷，只由判官决定。`propose` 的回答照样挪动 fame。
- **结果。** 掷出的结果和 goodwill 的一样就是生效的回应，不再问判官；拒绝的代价就是这个动作被拒的代价（见[被拒绝的动作](#被拒绝的动作)）。

为了这一掷，fame 在带动作的 1:1 回合上、掷之前读一次；不带动作的回合不为它读 fame，读失败时按 `0` 算。别的它都不改变：离线时的回复、ghost 那一掷、喜好掷骰、被拒时 bond 和 chemistry 两条线的代价都不变。例外是 [`[tasks.embedding.recall_chance]`](memory-layers.zh.md#召回)：配置了这张表之后，召回共享记忆时另外再读一次 fame，不管带不带动作，群聊、语音和她自己发的消息也一样；fame 高于 `0` 会提高每条共享记忆显示的概率。

判官从来看不到 fame，只知道那一掷定下的结果。决策审计会记下它（`companion_decision_events.inputs.fame`，在带动作的回合上，是回合开始时读到的值；`goodwill_roll` 报告 goodwill 与 fame 合掷的那一掷）。五个常量在 `eros-engine-core/src/fame.rs` 里，不是旋钮。

## 谁在读好感度

- `[relationship]`：状态行、两个档位的组合关系（状态是 `ex` 时是前任关系）、前任的相处行和冷战行；都没话可说时是基础对四象限（见 [`[relationship]`](#relationship)）。
- `[mood]`：逐轴阈值门（冷淡禁令与热络解锁）。
- `[feelings]`：LLM 写就的感受分句，存在好感度行上（`feeling_clause`，在有
  移动的回合和动作被拒绝而降档的回合重写）。
- `[reply_length]`：由 scope 复合 `length_score` 选出的三档固定上限
  （切点 `0.25` / `0.55`）。
- 逐回合骰子（`TurnNudges`）否决：与 `[mood]` 相同的冷淡门槛
  （`warmth ≤ 0.2` / `trust < 0.3` / `intrigue < 0.3`）。
- PDE 判官上下文：intimacy 档（`1..=3` 的画图闸门，取
  `max(bond, chemistry)`；档 3 在 `0.76` 开启，刻意落在档 4 内部而不是档 5
  的边界上）、patience 分带，以及一行 `[关系]`，让它的接受与拒绝和这段关系对得上：
  `[关系] 状态={说法}；冷战中={是|否}`（`engaged` 读作 已订婚）。状态为 `none` 时，冷战期间这一行是 `[关系] 冷战中=是`，
  否则不出现。它不带组合关系。判官审计的 `inputs` 记下 `relationship_status` 与 `cold_war`。
- 群聊导演：每位成员的 Bond 与 Chemistry 档位标签和 intimacy 档，从该成员的
  1:1 会话里读取，从不写入。
- 生活事件抽取：intimacy 档决定能否抽到 `ex_message`、`breakup` 与 `period_scare`（档 1 时不会抽到）、
  `sudden_desire` 与 `pregnancy_scare`（只在档 3），以及 `busy`、`in_battle` 和女性角色的 `out_shopping`
  讲不讲出来（档 2 起）；从档 2 起，她也会说自己想要购物小发现（`saw_bag`、`saw_clothes`）里看中的东西
  （见 [events 路由](api-reference.zh.md#post-v2compsessionsession_idevents)）。
- 冷战：最近几个被判官评过的回合里判官给的耐心档，决定冷战的开始与结束，也是她提出分手的依据
  （见[冷战](life-events-needs.zh.md#冷战)）。
- 关系选择与浪漫选择：关系状态、领先的那条线和它的档位，以及最近几个被判官评过的回合推算出的 `warmth`、`patience`，
  决定她要不要告白、提出结成伙伴、求婚，或者提出上床或一起睡；除了结成伙伴，前提都是调用方的 scope 把这一对标明为浪漫相容
  （见[这些选择](life-events-needs.zh.md#浪漫选择)）。上床的请求[不戴套](life-events-needs.zh.md#她不戴套的请求)与否也由 chemistry 和 bond 的档位决定；
  为了[出气](life-events-needs.zh.md#出气)的请求读 bond 的档位，以及 chemistry 是不是在 0 以下。
- 一起旅行：bond 档位和最近几个被判官评过的回合推算出的 `warmth`、`patience`，决定她要不要提议一起去旅行
  （见[一起去旅行](life-events-needs.zh.md#一起去旅行)）。
- 召回门控：时间衰减后那行的 Bond 和 Chemistry 档位，决定每一层召回多少条；另有两类内容只看
  Chemistry 档位：`love` 观念和标为 `romance` 的共享记忆从第 2 档起才进 prompt，`kink` 观念和标为 `kink` 或 `sexuality` 的共享记忆从第 4 档起。
  这两类观念还要求 scope 是 `full` 或 `insights_only`。没有记录的组合两条线都按第 1 档算。
  文字、群聊、语音和改图请求生成的文字回复都读衰减后的值（见 [memory-layers.zh.md](memory-layers.zh.md#亲密度门控)）。
- Ghost 打分：`score = (1−intrigue)·0.4 + (1−patience)·0.4 + tension·0.2`，
  `intrigue` 与 `tension` 低于 `0` 时按 `0` 读，带硬否决（前 10 条消息、连续 ghost ≥2、1 小时冷却），阈值 `0.65`，会话已经
  ghost 过一次后升为 `0.85`。
- 故事导演：六轴和两个档位标签之外，还读关系状态和冷战标记，作为引擎记录的事实，它写的 `user_relationship` 不得与之矛盾
  （见 [world-system.zh.md](world-system.zh.md#world-stories人生故事)）。
- goodwill 掷骰：1:1 回合开始时读到的 goodwill，决定一些动作在判官之前的结果，放行一些离线时的文字轮次，让一些文字轮次被 ghost，也从被拒动作的降幅里减掉一部分；它还是一次洗澡的那一掷允许她提议更进一步的概率（见 [goodwill](#goodwill)）。没有提示词读它。
- fame 那一掷：带动作的 1:1 回合开始时读到的用户 fame，在既不是加成的回合、也不是 `sex_together` 的动作上，和 goodwill 一起参与判官之前的那一掷（见 [fame](#fame)）。没有提示词读它。
- 按概率注入（部署设置了才有）：Bond 档位连同 fame，决定召回的共享记忆显示的概率（见 [memory-layers.zh.md](memory-layers.zh.md#召回)）；Chemistry 档位连同 goodwill，决定一行观念显示的概率（见 [insights.zh.md](insights.zh.md#聊天-prompt)）。两者读的都是带符号的档位。

## `affinity.rs` 与 `scope.rs`

**各自是什么。** `crates/eros-engine-core/src/affinity.rs` 是模型本身：状态
结构体、写入管线的各步和 demo 会话用的逐轮形式（`grade_turn`）、基础对派生、时间衰减、Bond/Chemistry 分数、
档位、标签；其他会话的回合走旁边 `affinity_window.rs` 里的 `grade_windowed`。`crates/eros-engine-core/src/scope.rs` 是逐请求的注入闸门：
`AffinityScope`（六个布尔量，决定哪些轴可以影响*这一次*请求的提示词）加
`MemoryScope`；它管提示词注入与 `length_score` 的门控，请求记录下来的 `affinity_scope` 还是
`romance_compatible` 判断一对关系有没有资格得到浪漫生活选择的依据（逐轮也决定提示词读[组合关系](#组合关系)的哪一列）。

回复之后，记忆写入、好感度评估和观念的读取都不读 scope。她的表情、标签调用和场景秘书在任何 scope 下都运行，只是从 scope 读出的性向相容，
决定它们的输入里某些动作和事件怎么措辞。scope 能关掉的写入只有感受句（`feeling_clause`）：它按请求带的轴改写，scope 里一个轴都没有时不改写。

**共享什么。** 两者都在 core 里；都把六轴分成两个命名的半区；scope 的否决与
门控判定和模型侧的冷淡指令读同一套门槛，所以被否决的轴和冷淡的轴讲的是
同一个故事。

**差异在哪，而且差异是刻意的。**

1. 写与读：`affinity.rs` 拥有状态与它如何移动；`scope.rs` 从不写任何东西。
   3.1 的写侧 scope 调向在 4.0 已退役，`affinity_scope` 回到只管读侧，端点
   派生也绝不能读 scope。B(x) 已经把每一次线的变化（包括任何调速）传导给
   端点，派生层若再读 scope，同一请求会沿两条路径落到同一端点上两次；下面
   第 3 点的交叉命名是第二个理由。
2. 分组本身不同。`affinity.rs`（2.0+ 的线）：`bond = trust+intrigue`，
   `chemistry = intimacy+tension`，基础对在两线之外。`scope.rs`（1.0 时代
   的分割）：`AffinityScope::bond()` = `warmth+intimacy+tension`（朋友感），
   `AffinityScope::chemistry()` = `trust+intrigue+patience`（暧昧感）；
   `length_score` 把每个激活的三元组求和除以 3，两个半区都激活时再对
   两者取平均。
3. scope 的两个名字相对 2.0+ 的线是**交叉**的：被叫做 `bond` 的三元组里装的
   是 Chemistry 线的轴，反之亦然。从结构上看，1.0 的分割把每个端点和今天
   放大它的那条线归成一族（`warmth` 配 `intimacy`/`tension`，`patience` 配
   `trust`/`intrigue`），这正是 4.0 的耦合关系显式化出来的同一族，只是两个
   *线名*落反了。
4. 这是一处已知且刻意保留的瑕疵：给 scope 改名或重新分组会改变
   `length_score` 的输入，让既有调用方的回复长度发生回归。默认 scope 是
   `bond()`（`warmth`/`intimacy`/`tension` 三元组）。不要「修正」它，也不要
   让 scope 参与派生或写入路径。

## 持久化与 API

### 生成列

`bond`、`chemistry` 是 Postgres
`GENERATED ALWAYS … STORED` 列，直接算在线轴上（迁移 `0097` 起，bond 为 `LEAST(1, GREATEST(-0.62,
(a+b)/2))`，chemistry 为 `LEAST(1, GREATEST(-0.35, (a+b)/2))`）；DB 在每次写入时重算，不可能漂移。公式在代码里镜像一份
（`bond_score`/`chemistry_score`），两处要保持同步。

### 端点档位

`warmth_grade` / `patience_grade` 是 `SMALLINT NOT NULL DEFAULT 2`，范围
检查 `1..=3`；`warmth`/`patience` 两个缓存列用档 2 的
派生值回填。

### pending_deltas

`pending_deltas` JSONB 只存线轴（4.0 起如此；旧行里残留的 `warmth` 键被
忽略并自然排空）。`NULL` 读作全零。里面是收口之间存着的规则微调，以及收口或被拒动作的结论里不到 `AFFINITY_DELTA_THRESHOLD` 的部分；
一条线的余额在它下次收口或约会结算时落地，降档时清零。

### 关系状态的两列

`engine.companion_affinity` 上的两列（迁移 `0088`）承载[关系状态](#关系状态)：

- `relationship_status text NOT NULL DEFAULT 'none'`，CHECK 限定为八个键之一；
- `cold_war_since timestamptz`，冷战开始的时刻；`NULL` 表示没有冷战，它是冷战标记唯一的载体。

它们就是权威：状态从不从生活选择或聊天消息里重新推算。写这两列不动这一行的 `updated_at`，因为那是时间衰减的时钟；被接受的分手那一次写入先做了衰减，所以会动它（见[分手的代价](#分手的代价)）。

### goodwill 列

`engine.companion_affinity` 上的 `goodwill double precision NOT NULL DEFAULT 0`（迁移 `0099`），CHECK 限定在 `[-1, 1]`：[goodwill](#goodwill) 唯一的载体。这一列之前写下的行读作 `0`。

### user_metadata 表

`engine.user_metadata`（迁移 `0100`）存 engine 按用户保留的东西，每个用户一行，每个事实一列：

- `user_id uuid PRIMARY KEY`，不带外键，和 `engine.*` 里其他引用用户的列一样；
- `fame double precision NOT NULL DEFAULT 0`，CHECK 限定在 `[-1, 1]`：[fame](#fame) 唯一的载体；
- `updated_at timestamptz NOT NULL DEFAULT now()`，fame 每动一次就跟着更新。

没有这一行的用户读作 fame `0`；第一个挪动 fame 的回答建出这一行。[抹除这个用户](insights.zh.md#抹除)时删掉它。

### 事件行

每个增量回合向 `companion_affinity_events` 追加一行：

- `deltas`：本轮线轴的原始分，衰减前：档位换算乘权重（收口的，或 `activity` 行的），加上本轮的规则微调；存着的微调也记在得到它的那一轮。这里的
  `warmth`/`patience` 恒为 `0.0`，`life_choice` 行除外，它的 `deltas` 与
  `effective_deltas` 相同（见[上文](#生活选择的降档与冷战减半)）。
- `effective_deltas`：实际应用的逐轴变化，`after − before`；基础对上它
  就是本轮派生 delta。demo 会话之外，既没有收口、也没有被拒动作的回合，线轴都是 `0`。
- `context`：`affinity_reason`、`eval_skip_reason`、判官原样的有符号
  `grades`、窗口键（见下）、门的 `pending_after`，以及端点审计（本轮实际读到时的
  `warmth_grade`/`patience_grade`、`boost_warmth`/`boost_patience`、
  `decay_factor`、`units`）；被收税的回合另有 `cross_penalty_assessed`；动作被拒绝而降档的回合另有
  `tier_drop`（`bond` | `chemistry` | `both`），标明被降的那条线，两条线都降时为 `both`；冷战减半了为正的增长时，另有 `growth_scale`（`0.5`）。
  生活选择自己的 `life_choice` 行，`context` 是 `life_choice` 与 `choice_id`（见[上文](#生活选择的降档与冷战减半)）。
  约会的 `activity` 行另有 `activity_id`、`turns`、`weight`、判官的 `reason`，上限限住某条线时还有 `capped`（见[上文](#约会)）。
  `relationship` 行的 `context` 是 `from` 与 `to`（状态键），冷战标记切换了时另有 `cold_war`（`entered` | `ended`），
  她的请求被回答而挪动时另有 `choice_id`（见下）。`ghost` 行的 `context` 是空的，因 [goodwill](#goodwill) 而 ghost 时另有 `cause`（`goodwill`）。

  `grades` 只含本轮判过的线的轴，一条都没判时不出现：收口之间的回合，以及跳过、失败或畸形的评估。demo 会话的行始终有四个轴，没判时为零；`activity` 行的结论也给四个轴。这两种行都没有下面三个键。

  | 键 | 何时出现 | 值 |
  |----|---------|----|
  | `window` | 本轮收了某条线 | 每条收口的线的计数回合数和权重：`{"chemistry": {"turns": 3, "weight": 2.0}}` |
  | `graded_alone` | 判了被拒绝的动作 | `true`；这时 `grades` 有四个轴，只按了按钮、为正的档位不提交时也照样记下 |
  | `nudged` | 本轮给了规则微调 | 轴名：`["intrigue"]`、`["tension"]`，或两个都有 |
- `user_message_id`：对 `chat_messages` 的真外键，
  `ON DELETE SET NULL`；`proactive`/`time_decay`/`life_choice`/`activity` 行与迁移前写入的行为
  `NULL`，不回填。用户自己的 `propose` 或 `break_up` 挪动了状态时，`relationship` 行带它；由她的请求或耐心连续挪动时为 `NULL`。
- `label_changes`（见「档位与标签」）、`effective_line_deltas`（本轮精确的
  bond/chemistry delta，没动的线为 `0`，API 上服务为 `effective_deltas_computed`）、
  `state_after`（本轮结束时的整个向量，其中 `bond_tier` / `chem_tier` 带符号，另有 `warmth_grade`、`patience_grade`、`goodwill`、`ghost_streak`、`total_ghosts` 和 `updated_at`）。`state_before`
  列存在但不对外服务，要重放请直接查表。

`event_type` 取值为 `message`、`ghost`、`gift`、`proactive`、`time_decay`、`life_choice`、`activity` 或 `relationship`。
后四个不是回合：逐轮 delta 路由只读 `message`、`gift`、`proactive` 和 `ghost`。

状态或冷战标记每变一次，就在做出这次变化的事务里写一行 `relationship`，也只在变了时写：回答之后两者都没变（例如从 `peer`
拒绝 `partner_up`）就不写。它的 `deltas` 保持默认值，不取状态快照；只有被接受的分手那一行例外，即从可分手的状态变为 `ex` 的那一行：它带着数字相同的 `deltas` 与 `effective_deltas`、`label_changes`、`effective_line_deltas`、`state_before` 和 `state_after`（见[分手的代价](#分手的代价)）。它不算被判官评过的回合，但会挪动生活选择的连续起算点。

### API 表面

`GET /bff/v1/comp/affinity/{session_id}` 与按用户列出的
`GET /bff/v1/comp/affinities/{user_id}` 返回 `AffinitySnapshot`，读取时刷新
（`apply_time_decay` + `refresh_endpoints`）：

```json
{
  "warmth": 0.52,
  "trust": 0.08,
  "intrigue": 0.12,
  "intimacy": 0.05,
  "patience": 0.27,
  "tension": 0.04,
  "bond": 0.10,
  "chemistry": 0.045,
  "bond_tier": 1,
  "chem_tier": 1,
  "bond_label": "acquaintance",
  "chemistry_label": "spark",
  "relationship_status": "none",
  "cold_war": false,
  "composed_relation": null,
  "goodwill": 0.0,
  "ghost_streak": 0,
  "total_ghosts": 0,
  "updated_at": "2026-08-16T12:00:00.000000Z"
}
```

`bond` 在 `−0.62..=1`，`chemistry` 在 `−0.35..=1`，四条线轴最低到所属线的下限，`warmth` 与 `patience` 仍在 `0..=1`。
`bond_tier` 是 `−3, −2, −1, 1..=5` 之一，`chem_tier` 是 `−2, −1, 1..=5` 之一，从不为 `0`；第 −1 档的标签报 `acquaintance` / `spark`。
`relationship_status` 是八个状态键之一，`cold_war` 表示是否在冷战。`composed_relation` 是真实档位那一格的键，两个档位都是 `1` 或 `−1` 时为 `null`；`relationship_status` 是 `ex` 时，它是十二个[前任关系](#前任关系)之一，从不为 `null`。
不套用这一对的相容与否（见[组合关系](#组合关系)）。`goodwill` 是存下的 [goodwill](#goodwill)，`−1..=1`，只读。生活选择的回答（它的 JSON 响应和流里的 `resolved` 帧）和约会的结束路由返回同样的形状。

这两个读取把快照放在一个响应体里，响应体在顶层另带用户的 fame，与 `session_id`（列表上是 `user_id`）并列：

```json
{
  "session_id": "…",
  "affinity": { "…": "上面的快照" },
  "fame": 0.04
}
```

`fame` 是存下的 [fame](#fame)，`−1..=1`，没有那一行的用户为 `0`，只读；`affinity` 为 `null` 时它也在，列表的每一页都带同一个值。它不是快照的字段，因为快照属于这段关系；别的响应都不带它。

`GET /bff/v1/comp/affinity/{session_id}/event` 返回逐回合事件。大多数回合线的数字是 `0`，到收口才有值；下面这一轮两条线都收了口：

```json
{
  "session_id": "…",
  "event": {
    "event_id": "…",
    "event_type": "message",
    "effective_deltas": {
      "warmth": -0.010, "trust": 0.079, "intrigue": 0.0,
      "intimacy": 0.0, "patience": 0.010, "tension": -0.080
    },
    "effective_deltas_computed": {
      "bond": 0.039,
      "chemistry": -0.040
    },
    "label_changes": {
      "bond": { "from": "acquaintance", "to": "friend" }
    },
    "state_after": {
      "warmth": 0.25, "trust": 0.21, "intrigue": 0.09,
      "intimacy": 0.04, "patience": 0.28, "tension": 0.02,
      "bond": 0.15, "chemistry": 0.03,
      "bond_tier": 2, "chem_tier": 1,
      "warmth_grade": 2, "patience_grade": 2, "goodwill": 0.0,
      "ghost_streak": 0, "total_ghosts": 0,
      "updated_at": "…"
    },
    "created_at": "…"
  }
}
```

三个附加字段（`effective_deltas_computed`、`label_changes`、`state_after`）
都直接读自事件行。

## 调参旋钮

服务端环境变量，逐项回退到默认值：

| 环境变量 | 默认 | 含义 |
|---------|---------|---------|
| `AFFINITY_GRADE_UNIT_BOND` | `0.0786` | trust/intrigue 每档原始分 |
| `AFFINITY_GRADE_UNIT_CHEM` | `0.0266` | intimacy/tension 每档原始分 |
| `AFFINITY_NEG_FACTOR` | `1.5` | 负向原始分的额外乘数，保持「涨得慢、跌得快」 |
| `AFFINITY_TIER_DECAY` | `1.0,0.70,0.45,0.25,0.10` | 档 1–5 的正向阻尼，线在 `0` 以下时取档 1 的（逗号分隔；不是恰好 5 个有限非负值就整表回退默认） |
| `AFFINITY_CROSS_PENALTY_RATIO` | `0.8333` | κ_line = ratio × u_line，盈亏平衡点与单位无关 |
| `AFFINITY_CROSS_PENALTY_START` | `0.35` | 跨线惩罚坡道起点（y₀） |
| `AFFINITY_DELTA_THRESHOLD` | `0.0` | 提交阈值 θ；`0` = 每次收口都提交 |
| `AFFINITY_DEMO_BOOST` | `1.4` | `metadata.is_demo` 会话的判官正分乘数 |
| `AFFINITY_CHEM_WINDOW_TURNS` | `3` | chemistry 窗口的计数回合数（见[窗口](#窗口)）；整数，`1` 或以上 |
| `AFFINITY_BOND_WINDOW_TURNS` | `5` | bond 窗口的计数回合数；取值范围同上 |
| `AFFINITY_CHEM_WINDOW_WEIGHT` | `2` | chemistry 收口的结论抵几个回合；`0` 或以上 |
| `AFFINITY_BOND_WINDOW_WEIGHT` | `1` | bond 收口的结论抵几个回合；取值范围同上 |
| `AFFINITY_FLOOR_RATIO` | `0.2` | 端点托底 φ；域上限 `0.24`，永远压不过非冷淡裁定 |
| `AFFINITY_TIME_DECAY_RATE` | `0.02` | 端点缺席衰减（每天） |
| `AFFINITY_TIME_DECAY_FLOOR` | `0.5` | 端点缺席衰减下限 |
| `AFFINITY_ACTIVITY_TURN_SHARE` | `0.25` | 约会里每个有效回合的权重（见[约会](#约会)）；`0` 或以上 |
| `AFFINITY_ACTIVITY_TURN_CAP_SHORT` | `12` | `short` 约会最多计入的回合数；非负整数，`0` = 约会什么都不挪动 |
| `AFFINITY_ACTIVITY_TURN_CAP_MID` | `32` | `mid` 约会最多计入的回合数；取值范围同上 |

启动时逐个标量做域检查，非有限或越域的值保持默认并打警告；环境变量打错字
只会退回默认，不会进入管线。`0.35` 枢轴与 `B_MAX = 1.5` 是代码常量而非旋钮，goodwill 的八个常量（见 [goodwill](#goodwill)）和 fame 的五个常量（见 [fame](#fame)）也是。

## 源码

- `crates/eros-engine-core/src/affinity.rs`：类型、写入管线的各步和逐轮形式 `grade_turn`（demo 会话、角色之间的关系用它）、
  端点派生、时间衰减、bond/chemistry 分数、档位、标签、`diff_labels`；约会用的
  `grade_weighted`、`cap_line_shift` 和 `AffinityTuning::activity_weight`；`break_up_chemistry`
- `crates/eros-engine-core/src/affinity_window.rs`：哪些回合计数（`turn_kind`）、一个回合对一条线做什么（`LineTurn`）、按窗口的线数学（`grade_windowed`）
- `crates/eros-engine-core/src/pde.rs`：两种规则微调
- `crates/eros-engine-core/src/goodwill.rs`：goodwill 的一步（`stepped`）和它的掷骰（`action_roll`、`replies_offline`、`ghosts`）以及各常量；回合的加成（`Lift`、`lift_of`、`accept_chance`、`refusal_relief`）、读过她的周期之后的接受概率（`chance_to_accept`）和从被拒降幅里减掉的部分（`drop_relief`）
- `crates/eros-engine-core/src/fame.rs`：fame 的常量，接受某个动作加多少（`accept_value`），从一个存下的回答换到另一个时挪多少（`moved`），以及哪些回合的那一掷读 fame（`in_roll`）；那一掷本身是 `goodwill::action_roll`
- `crates/eros-engine-core/src/relationship.rs`：状态和它们的说法、`settle`（迁移表）、`composed_relation`、`ex_relation`、`relation_name`、
  `leading_line`、冷战的连续规则、`sleep_ask_is_sex`
- `crates/eros-engine-core/src/scope.rs`：`AffinityScope` / `MemoryScope`、
  `length_score`、`romance_compatible`（见「`affinity.rs` 与 `scope.rs`」）
- `crates/eros-engine-store/src/affinity.rs`：`AffinityRepo`
  （`persist_windowed_turn`、`last_closes`、`window_events`、`persist_with_event`、`record_ghost`、`persist_life_choice_drop_in_tx`、`persist_activity_in_tx`、`last_judged_endpoints`、
  `write_relationship_in_tx` 和它背后分手的那一次写入、`set_cold_war`）；`write_graded` 挪动 goodwill；
  表、事件类型、关系状态的两列、两个生成列的下限和 goodwill 的列都在 `migrations/0000_baseline.sql`
- `crates/eros-engine-store/src/chat.rs`：`window_rows`，一段对话的各行
- `crates/eros-engine-store/src/user_metadata.rs`：`UserMetadataRepo::fame`（读取）与 `move_fame_in_tx`，即在存动作回答的事务里挪动 fame（`ChatRepo::set_action_response`，被接受的 `date` 则是 `ActivityRepo::accept`）；表在 `migrations/0000_baseline.sql`
- `crates/eros-engine-server/src/pipeline/activity.rs`：约会的结算和约会判官调用
- `crates/eros-engine-store/src/life_choices.rs`：`LifeChoiceRepo`
  （选择行、连续起算点）
- `crates/eros-engine-server/src/pipeline/life_choice.rs`：冷战的开始与结束、她的各种请求、`growth_scale_for`（冷战减半）
- `crates/eros-engine-server/src/pipeline/affinity_window.rs`：`plan_turn`，定下一个回合收哪些线、给哪些微调、看哪一段
- `crates/eros-engine-server/src/pipeline/post_process.rs`：LLM 评估、
  档位解析
- `crates/eros-engine-server/src/prompt.rs`：好感度 → 态度指令 + 评估提示词；`relationship_ground`（`[relationship]` 段落）
- `crates/eros-engine-server/src/pipeline/stream.rs`：`build_pde_ctx`（判官的 `[关系]` 一行）；用户 `propose` 与 `break_up` 的状态门槛；goodwill 掷骰与 `record_goodwill_ghost`；带动作的回合上对 fame 的读取（`fame_or_zero`，读失败按 `0`），交给回答写入的接受值，以及审计 `inputs` 里的 `fame`（`pde_inputs_snapshot`）
- `crates/eros-engine-server/src/routes/dto.rs`：`AffinitySnapshot`
  （合成分、标签、关系状态、冷战、组合关系、goodwill）
- `crates/eros-engine-server/src/routes/bff/affinity.rs`：BFF 好感度表面
  （value + event）；两个读取顶层的 `fame`
- 设计 spec：`docs/superpowers/specs/2026-08-16-affinity-40-design.md`，
  线的数学、端点派生、档位
- 设计 spec：`docs/superpowers/specs/2026-08-17-affinity-41-design.md`，
  档位列落库、事件状态快照、绝对值端点
- 设计 spec：`docs/superpowers/specs/2026-10-05-chat-user-actions-design.md` —— 用户动作、判官的接受与拒绝、降档
- 设计 spec：`docs/superpowers/specs/2026-10-19-life-events-shopping-gatherings-and-ask-for-space-design.md` —— 生活选择的机制、回答带来的降档（其中的提出分开已退役）
- 设计 spec：`docs/superpowers/specs/2026-11-12-activity-sub-session-design.md` —— 约会作为子会话、加权的结论和一档上限
- 设计 spec：`docs/superpowers/specs/2026-11-23-affinity-50-design.md` —— 关系状态、冷战与冷战减半、组合关系
- 设计 spec：`docs/superpowers/specs/2026-12-08-affinity-51-design.md` —— `0` 以下的档位、它们的名字和组合关系
- 设计 spec：`docs/superpowers/specs/2026-12-10-break-up-chemistry-ex-relations-seven-actions-and-card-v1-6-2-worlds-design.md` —— 分手的代价、前任关系
- 设计 spec：`docs/superpowers/specs/2026-12-13-water-group-and-goodwill-design.md` —— goodwill、它的一步和它的掷骰
- 设计 spec：`docs/superpowers/specs/2026-12-19-goodwill-and-bond-lifts-on-fkk-and-unprotected-sex-design.md` —— 加成的回合，以及对不戴套的拒绝的软化
- 设计 spec：`docs/superpowers/specs/2026-12-19-goodwill-and-bond-soften-a-refusals-drop-design.md` —— goodwill 和 bond 从被拒降幅里减掉的部分
- 设计 spec：`docs/superpowers/specs/2026-12-19-fame-design.md` —— fame、它怎么动、它参与的那一掷
- 设计 spec：`docs/superpowers/specs/2026-12-24-affinity-52-design.md` —— 窗口、看的一段、一次收口抵多少
