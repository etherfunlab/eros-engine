# 生活事件与需求

[English](life-events-needs.md) · [中文](life-events-needs.zh.md)

角色有自己的一天，有两类状态跟着这一天走。**需求**是四项水平（社交欲、情感需求、外出、享受），
和六项情绪（焦虑、低落、烦躁、害怕、兴奋、玩心）合在一起，是她自己的一份状态。改动它的是 engine：
按用户这条消息上的标签、按消息本身、按她接受了什么、按她这一天里发生的事，也按时间。**生活事件**是发生在她身上的事，调用方来要的时候才抽：
一趟出差、一场病、路上遇到的一只流浪猫、一个小时没看手机。需求和事件都以平实的当前事实交给判官和回复，
情绪则作为 `[mood]` 里的几行进入回复。事件不告诉她该怎么表现；例外是本身就是沉默的事件（离线类种类）。
角色卡上给了她时钟的角色，夜里还会睡觉（见[睡眠](#睡眠)）。两者之上还有第三件事：**生活选择**。她可以向用户问两人到底是什么关系（告白、提出结成伙伴、求婚、分手），
也可以提出一起过夜、一起洗澡、一起去旅行、一起吃饭，或请用户保释她（见[生活选择](#生活选择)）；用户把她的耐心磨光了，这一对就会陷入冷战（见[冷战](#冷战)）。

请求与响应的形状见 [api-reference.zh.md](api-reference.zh.md)，判官的上下文和 verdict 见
[model-config.zh.md](model-config.zh.md#taskspde_decision--opt-in-llm-pde-判断器)。
本页讲各部分怎么运转、怎么配合。

## 速览

| | 需求 | 生活事件 |
|---|---|---|
| 是什么 | 十项水平：四项需求（`social`、`emotional`、`outing`、`indulgence`）和六项情绪（`anxiety`、`dejection`、`irritability`、`fear`、`elation`、`play`），各为 `low` / `mid` / `high` | 发生在她一天里的事，分四个类别 |
| 谁写入 | engine，在配了判官 prompt 的部署里，每个走到回复那一步的 1:1 文字回合（见[谁来改动它](#谁来改动它)） | 调用方的 `POST /v2/comp/session/{session_id}/events`，种类由 engine 选 |
| 存在哪 | 这一回合那行用户消息的 `metadata.needs`，是她状态的一份快照 | `engine.persona_events`，外加讲述它的那条消息（她不讲的离线类种类没有） |
| 范围 | 每个角色实例一份状态，跨它所有的 session | 同左 |
| 时间 | 读取时往前推算；回合之间什么都不存 | `started_at` 与 `ends_at`；冷却从开始时刻算起 |
| 需要 LLM 判官 | 需要 | 不需要 |
| 判官看到 | `[需求]` 行 | `[近期事件]` 行 |
| 回复看到 | `- 此刻的需要：…`，情绪则是 `[mood]` 里的几行 | `- 正在经历：…` 与 `- 刚才：…` |
| 画图合成器看到 | — | `[此刻状态]` 段 |
| 调用方拿到 | `body_state` 帧和 `GET …/effects` 上的 `needs` | events 路由的响应；`GET …/effects` 上的 `event`、`background_event` 与 `cycle_event` |

语音通话读需求、不读事件。群聊轮次不读需求；发言人的事件用于她的图，在她的回复里只用于穿着那一行（见[群聊](group-chat.zh.md#v1-不包含)）。她夜里的睡眠由角色卡上的时钟推出，哪里都不存；调用方从 `GET …/effects` 的 `sleep` 读到它（见[睡眠](#睡眠)）。细节见下文。

## 需求

### 十个维度

她的状态是十个 0 到 1 之间的数值。其中四个是**需求**：静息在中间，两头都有含义。

| 需求 | `low` | `high` | 回复里的措辞，`low` / `high` |
|---|---|---|---|
| `social` | 不想有人陪 | 想找人说话 | 不想跟人打交道 / 想找人说说话 |
| `emotional` | 心里满足 | 很想被在乎 | 心里挺满足 / 很想被在乎 |
| `outing` | 只想待在家里 | 想出门 | 只想待在屋里 / 想出门走走 |
| `indulgence` | 没有这个念头 | 对成瘾物的渴求：抽根烟、喝一杯、来口大麻、喝杯咖啡、吃顿好的 | — / 很想抽根烟、很想喝一杯、很想抽口大麻、很想喝杯咖啡、很想吃顿好的或很想放纵一下（[见下](#状态出现在哪)） |

另外六个是**情绪**：静息在低处，只有升起来才有含义。四个是负面的，两个是正面的。

| 情绪 | | 升起来时，她 |
|---|---|---|
| `anxiety` | 负面 | 心里不踏实 |
| `dejection` | 负面 | 情绪低落 |
| `irritability` | 负面 | 心烦 |
| `fear` | 负面 | 害怕 |
| `elation` | 正面 | 兴致很高 |
| `play` | 正面 | 想玩闹 |

engine 的运算之外，所有读取方读到的都是由数值读出的水平：

| | `low` | `mid` | `high` |
|---|---|---|---|
| 需求 | 低于 0.35 | 0.35 到 0.65 | 高于 0.65 |
| 情绪 | 低于 0.45 | 0.45 到 0.65 | 高于 0.65 |

没有任何模型读或写数字：prompt 里带的是用词写出的水平，调用方拿到的也是水平。对需求来说，`mid` 是不值一提的中间；对情绪来说，`low` 才是。

### 谁来改动它

只有跑着可选的 LLM 判官（配置了 `[tasks.pde_decision].filter_prompt`）的部署才有这份状态。没有判官就没有：
没有 `[需求]` 行，回复里没有对应的行，帧和 effects 路由上的 `needs` 为 `null`，事件抽取里没有需求系数，
语音通话里也没有。

没有模型给这份状态打分。给用户消息定性的是一个标签，它在回复之后来自
[`[tasks.turn_signal]`](model-config.zh.md#tasksturn_signal--用户消息的标签opt-in)。
判官被问到时，在 `[需求]` 行上看到这份状态。`[tasks.turn_signal]` 是 opt-in 任务，不配时不加任何标签。改动状态的是 engine：

| 什么改动它 | 何时生效 | |
|---|---|---|
| 用户消息的标签 | 回复之后 | [用户消息的标签](#用户消息的标签) |
| 消息本身和它的时机 | 这一回合 | [消息本身](#消息本身) |
| 她接受的 give、gift、安抚性的举动或不戴套的一起上床 | 这一回合 | [give 会改动需求](#give-会改动需求) |
| 夜里睡着时被吵醒 | 这一回合 | [睡眠](#睡眠) |
| 生活事件 | 事件开始时 | [事件改动她的状态](#2-事件改动她的状态) |
| 回到静息、离开的时间、没等到的回复、一夜的睡眠 | 回合之间 | [回合之间的时间](#回合之间的时间) |

- **哪些回合会存。** 在配了判官 prompt 的部署里，每个走到回复那一步的 1:1 文字回合，都把这一回合之后她的状态
  存在自己那行用户消息上，键为 `metadata.needs`，不管这一回合的结局是回复、图片还是按分数掷出的 ghost。
  没问判官或判官失败的回合也照存：消息本身就是一项输入。
  存下的状态不含这条消息的标签，标签在回复之后再加上去（见[用户消息的标签](#用户消息的标签)）。写入会等它完成，才开始构建回复。写入失败只记日志，回合带着本来要写的状态继续往下走。
- **什么情况不存。** 因离线或 goodwill 掷骰而沉默的回合、所有群聊和语音回合、`/open` 开场白、事件消息、
  events 路由和生活选择的路由，以及没配判官 prompt 的部署里的每一个回合。
- **谁的状态。** 角色实例的。读取时跨该实例的所有 session 找最新存下的状态，所以再开一个会话不会让它清零。
  第一次存下之前，她处在静息状态，第一个存状态的回合从那里开始。
- **名义增量。** 本页各表里的数字是名义值。上升按剩余的余量的两倍缩放（`2 × (1 − 数值)`），下降按数值本身的两倍缩放，
  所以数值在 0.5 时正好挪动表里的那个数；它离被推向的那一头越近，挪得越少。负面情绪的下降停在她在这一项上的心境
  （见[下文](#回合之间的时间)）：安抚平复的是眼前这一刻，不是底下的东西。任何数值都不会低于它的下限：需求是 0.10，
  情绪在 0 到 0.03 之间。

`[需求]` 行背后的状态记在这一回合的决策审计行里；见
[llm-audit.zh.md](llm-audit.zh.md#pde-判官的-payload)。

### 用户消息的标签

回复之后调用一次
[`[tasks.turn_signal]`](model-config.zh.md#tasksturn_signal--用户消息的标签opt-in)，把用户这条消息归成一个标签，
engine 把它加到这条消息那一行上存的状态里，所以 `[mood]` 从下一回合起变化。它只在她回应了的 1:1 聊天回合上跑，
约会里的也算；纯按钮回合、只发图不打字、没被回应的回合、群聊和语音回合都不跑。之后用户又发了消息并已存下，
这个标签就丢弃。这个任务默认不配置，也没有内置 prompt；不配时她的状态只按其余各项变动。各标签的含义写在
`examples/model_config.toml` 里 `[tasks.turn_signal]` 的示例 prompt 中。

| `signal` | 用户这条消息 | `anxiety` | `dejection` | `irritability` | `fear` | `social` | `emotional` | `elation` | `play` |
|---|---|---|---|---|---|---|---|---|---|
| `affectionate` | 亲昵，表达在乎或喜欢 | −0.18 | | | −0.08 | −0.10 | −0.20 | +0.10 | |
| `playful` | 逗弄、开玩笑、打闹，包括假装威胁 | | | −0.10 | | | −0.08 | +0.08 | +0.20 |
| `vulnerable` | 示弱，不安，情绪脆弱 | +0.12 | +0.08 | | | | | | |
| `reassuring` | 安慰、肯定、给支持 | −0.25 | | | −0.15 | | −0.25 | | |
| `cold` | 冷淡、抽离，话短而没有温度 | +0.15 | +0.12 | | | +0.10 | +0.15 | | |
| `conflict` | 真的在争吵，情绪升级 | +0.20 | +0.15 | +0.15 | | | +0.15 | | |
| `distant` | 心不在焉，不想聊 | +0.12 | +0.10 | | | +0.12 | +0.12 | | |
| `struggling` | 说自己压力大、累、撑不住 | +0.12 | +0.12 | | | | | | |
| `hostile` | 单方面的攻击、嘲讽、重话 | +0.18 | +0.22 | +0.12 | | | +0.18 | | |
| `fear_separation` | 怕分开，怕对方离开或不在 | +0.15 | +0.10 | +0.08 | +0.20 | +0.15 | | | |
| `fear_death` | 提到死亡、自杀、重大事故或生命危险 | +0.30 | | +0.20 | +0.35 | | | −0.10 | −0.15 |
| `fear_concern` | 担心对方出事 | +0.20 | | | +0.28 | +0.12 | | | |
| `fear_general` | 其他的害怕或受惊 | +0.10 | | | +0.20 | | | | |
| `neutral` | 平常的一句话，没有情绪色彩 | −0.05 | | | | −0.04 | | | |

没有标签会改动 `outing` 或 `indulgence`。标签的作用受两条规则限制：

- **习惯化。** 15 分钟内再次给出同一个标签，这段时间里此前每出现过一次，它的分量就乘 0.7；状态里保留最近的八个标签。
  习惯化之后，一个标签对一个维度的改动不超过 0.25。
- **害怕的上限。** 一串消息里，`fear_*` 标签给 `fear` 加的总量以 0.60 为限。两个存状态的回合相隔超过 15 分钟，一串就结束。

### 消息本身

每个存状态的回合都会应用下面这些，不管标签是什么，没有标签时也一样；安抚类标签那一行跟着标签一起应用：

| 作用 | 什么时候 | 增量 |
|---|---|---|
| 接触 | 每次 | `social` −0.06 |
| 安抚 | 近期语境不是负面 | `dejection` −0.08、`anxiety` −0.025、`irritability` −0.020 |
| 安抚性的标签 | 标签是 `affectionate`、`playful` 或 `reassuring` | `anxiety` −0.075、`irritability` −0.060，各乘以该标签的习惯化系数 |
| 秒回 | 这条消息发出时，距她在这个 session 里上一条消息不超过 60 秒 | 正面语境：`anxiety` −0.10、`elation` +0.10；负面语境：`anxiety` +0.05、`irritability` +0.05 |
| 热聊 | 这条消息是这个 session 10 分钟内的第六条用户消息，或更靠后的一条 | 正面语境：`social` −0.20、`play` +0.12、`elation` +0.10；负面语境：`anxiety` +0.06、`irritability` +0.06 |

**近期语境**由这条消息之前 15 分钟内给出的标签读出：其中一半或以上是 `cold`、`conflict`、`distant`、`hostile`、`struggling`
或某个 `fear_*` 标签时为负面，否则为正面，一个标签都没有时为未知。两个时机信号自己不带方向，语境未知时什么都不做。一个回合可以两个都带。

消息带来的 `social` 下降（它的接触、它的标签、一次热聊）停在 0.50，也就是 `social` 的静息处：有人陪是回应了她想找人的念头，
不会把它变成想一个人待着。她接受的东西和发生在她身上的事可以让它更低。

### give 会改动需求

在 1:1 文字回合里，动作被她接受时，这个动作改动一次她的状态：

| 被接受的动作 | 增量 |
|---|---|
| `give` 的是 `cigarette`、`alcohol`、`herb`、`cuisine`、`dessert`、`ice_treat` | `social` +0.15、`indulgence` −0.30、`elation` +0.10 |
| `give` 的是 `medicine`、`coffee` | `social` −0.15、`indulgence` −0.15 |
| `give` 的是其他任何物品，包括 `food`、`soup` 和 `milk_tea`；以及 `gift` | `emotional` −0.08、`elation` +0.12 |
| `hug`、`hug_from_behind`、`kiss`、`french_kiss`、`pat` | `anxiety` −0.15、`dejection` −0.10、`emotional` −0.15 |
| `protection: false` 的 `sex_together` | `play` +0.20 |
| 其他任何动作 | 这一回合不改动 |

她有瘾的东西缓解那份渴求，也让她放松下来；药和咖啡正相反，让她收紧；其他递给她的东西，对她来说是被在乎。
数量不计：一次 give 只改动一次状态。她接受不戴套的上床，就当作是她自己想要：她对这件事的顾虑只体现在拒绝上
（见[激情组](#激情组)）。

*被接受*指这一回合实际生效的回应是接受。拒绝什么都不改动，不论是判官拒的、规则拒的还是掷骰拒的
（见[习惯掷骰](model-config.zh.md#taskspde_decision--opt-in-llm-pde-判断器)）。
失败放行的回合（判官失败）照“判官失败即接受”接受 give，所以改动在那里同样生效。

开启一件两人一起做的事的动作，在它自己那一回合什么都不改动。它写下的事件在开始时改动她的状态
（见[事件改动她的状态](#2-事件改动她的状态)），所以只算一次。算作给了一样东西的一起做的动作也是这样：
`smoke_together`、`smoke_weed_together`、`drink_together`、`hotpot_together`、`treat_meal`、`ask_treat_meal`、
`cook_together`、`bbq_together`、`seafood_together`、`treat_milk_tea` 和 `ask_treat_milk_tea`
（见[一起做的动作](#一起淋浴泡澡和蒸桑拿)）。唯一有自己一行的一起做的动作是不戴套的 `sex_together`：`protection`
在动作上，不在事件上，所以它的 `play` 在接受的这一回合生效，与它的 `having_sex_together` 开始时的改动并存。
戴套时这里什么都不加。约会里被接受的一起做的动作不写事件，所以事件那一份什么都不加；不戴套的 `sex_together`
的 `play` 照样生效。

语音和群聊回合不论有没有 give，什么都不改动。

### 回合之间的时间

回合之间什么都不存，也没有任何定时推进。读取时取最新存下的状态，把它往前推到读取的那一刻：推过这段时间、
这段时间里开始的事件（见[事件改动她的状态](#2-事件改动她的状态)）和她的夜晚（见[睡眠](#睡眠)）。

**回到静息。** 每个维度各有一个静息值，也就是她的气质，并按各自的时间常数朝它回落：

| 维度 | 静息值 | 时间常数 |
|---|---|---|
| `social` | 0.50（`mid`） | 6 小时 |
| `emotional` | 0.50（`mid`） | 8 小时 |
| `outing` | 0.50（`mid`） | 8 小时 |
| `indulgence`，没有习惯为 `true` | 0.50（`mid`） | 8 小时 |
| `indulgence`，一项习惯为 `true` | 0.70（`high`） | 12 小时 |
| `indulgence`，两项习惯为 `true` | 0.70（`high`） | 8 小时 |
| `indulgence`，三项及以上习惯为 `true` | 0.70（`high`） | 4 小时 |
| `anxiety` | 0.20（`low`） | 5 小时 |
| `dejection` | 0.15（`low`） | 8 小时 |
| `irritability` | 0.15（`low`） | 3 小时 |
| `fear` | 0（`low`） | 7 小时 |
| `elation` | 0.20（`low`） | 3 小时 |
| `play` | 0.25（`low`） | 3 小时 |

数值并不直接回到静息值。每个数值底下还有一个更慢的数值，是她在这个维度上的*心境*。数值按上表的时间常数回到心境。
心境跟着数值走，两者差得越远跟得越快，所以一段强烈的经历会在心境上留下痕迹，日常的起伏几乎不会；
心境自己再用 72 小时回到静息值，她睡着时快三倍。`outing` 和 `indulgence` 没有心境：它们直接回到静息值。

习惯指角色的 `smoking`、`alcoholic`、`drug`、`coffee`、`gluttony`、`sugar`、`salty`、`spicy`、`hotpot`、`ice`、`milk_tea`、`cooking` 十二个键（见[角色设置](#角色设置)）；`false` 和不写算作一样。
有一项或以上习惯的角色，`indulgence` 静息在 `high`；为 `true` 的越多，一次 give 缓解这份渴求之后，它回来得越快：
从静息状态起，接受一次她有瘾的东西之后，一项、两项、三项及以上习惯的角色分别在约 26、17、8.5 小时后重新读作 `high`。
BYOC 角色的这几个键在她的卡片上，engine 只在一轮对话里才打开卡片：在对话之外（`GET …/effects`，以及回放时退回到推算水平的那一步），
她的 `indulgence` 按没有习惯的角色回落，她也不睡觉。

**离开的时间。** `social` 随存下状态以来的时间上升：她醒着的每一个小时 +0.017，最多 +0.35，在读取时加到推算出的数值上。
它不参与回到静息的过程，所以一直保持到下一个存状态的回合，由那一回合存下的状态接住。从静息状态起，
醒着约九个小时后她读作 `high`，约二十个小时后这份上升到顶。离开的时间不给任何情绪加东西。

**没等到回复。** 存下状态的那一回合如果以她说话收尾（一条回复或一张图，不是 ghost），她就在等回复，从那一回合的用户消息起算：

| 过了 | 这段等待加上 | 在 `vulnerable` 的消息之后，加上 |
|---|---|---|
| 30 分钟 | | `anxiety` +0.12、`irritability` +0.08 |
| 1 小时 | `anxiety` +0.04、`irritability` +0.03 | `anxiety` +0.10 |
| 2 小时 | `anxiety` +0.03 | `anxiety` +0.08 |
| `anxiety` 合计 | 最多 +0.10 | 最多 +0.28 |

那一回合的消息，或它之前 15 分钟内的某一条被贴了 `vulnerable` 时，用右边一列。这段等待只在她醒着时计：
她一睡着就结束，到那时还没落下的节点就不再落下。

**推到哪个时刻**，取决于谁在读：

| 读取方 | 推到 |
|---|---|
| 文字回合：判官那一行，以及这一回合自己的输入所作用的状态 | 这一回合自己那行用户消息的发送时间 |
| `GET …/effects`、一次事件抽取 | 调用发生的时刻 |
| 语音通话 | 通话的第一轮，之后冻结 |

文字回合读的是严格早于自己这一行的最新状态，所以被重新驱动的回合，判官看到的还是同一行。常量在
`crates/eros-engine-core/src/drives.rs` 和 `crates/eros-engine-core/src/needs.rs`。

### 状态出现在哪

- **判官**在每个问到它的回合得到一行 `[需求]`，排在 `[近期事件]` 和 `[身体状态]` 之前：这一回合的消息之前、推到这一回合的状态。

  ```
  [需求] 社交欲=低 情感需求=高 外出=中
  [需求] 社交欲=高 情感需求=中 外出=中 享受=高 焦虑=中 低落=高
  ```

  `社交欲`、`情感需求` 和 `外出` 每次都在。`享受=高` 只在 `indulgence` 为 `high` 时出现，情绪只在 `mid` 或 `high` 时出现，
  用词是 `焦虑`（`anxiety`）、`低落`（`dejection`）、`烦躁`（`irritability`）、`害怕`（`fear`）、`兴奋`（`elation`）和 `玩心`（`play`）；
  没出现的，`享受` 读作“不高”，情绪读作 `low`（参考判官 prompt 里写明了这一点）。第一次存下状态之前读作 `[需求] 尚未判定`。
  这一行永远在，因为缺这一行会被读成“全是低”。判官不用对这一行做任何事：它是她此刻的状态，由 engine 给出。
- **回复**得到她的需求，按上表的顺序，用 `；` 连起来，作为 `[character_state]` 里的一行：

  ```
  [character_state]（这段关系里目前的状况，不是人设；与人设冲突时以人设为准，与上面的近况冲突时以这里为准）
  - 此刻的需要：想找人说说话；很想被在乎
  ```

  不在 `mid` 的需求才值得说，`indulgence` 只在 `high` 时。它在到达这个水平的那一回合说出来，也就是水平和此前存下的状态里不同的那一回合；
  之后按 0.7 的“已说次数”次方的概率说：说过一次后是 70%，说过两次后是 49%。这一回合没说的需求不进这一行，一项都没说就没有这一行。
  她没写文字的回合（ghost、只有图）什么都不说，也不算说过，所以在这种回合到达的需求由她下一条回复说出来。被重新驱动的回合重新掷。

  `high` 的 `indulgence` 点名一样她用的东西，每一轮从值为 `true` 的习惯键里随机挑一个：`smoking` 是很想抽根烟，
  `alcoholic` 是很想喝一杯，`drug` 是很想抽口大麻，`coffee` 是很想喝杯咖啡，`gluttony` 是很想吃顿好的，`sugar` 是很想吃点甜的，`salty` 是很想吃点咸的，`spicy` 是很想吃点辣的，`hotpot` 是很想吃顿火锅，`ice` 是很想吃点冰的，`milk_tea` 是很想喝杯奶茶，`cooking` 是很想下厨做顿饭；没有键为 `true` 时读作很想放纵一下。

  回复按算上了这条消息和她接受的东西之后的状态来写。这条消息的标签在回复之后才加上，所以不在其中。
- **情绪从不说出口。** 每项在 `mid` 或 `high` 的情绪给回复的 `[mood]` 块加一行固定的话，和好感度放进去的那几行并排，
  用同一个标题（绝不在回复里提及），这个水平保持多久就带多久：

  | 情绪 | `mid` | `high` |
  |---|---|---|
  | `anxiety` | 你心里有点不踏实，话里会多一点确认 | 你心里发慌，定不下神：语气发紧，容易多想 |
  | `dejection` | 你有点提不起劲，语气淡淡的 | 你心情很低落：没什么兴致，也不强撑着热情 |
  | `irritability` | 你有点烦，耐心比平时少 | 你心里很烦：语气冲，但不是冲着对方 |
  | `fear` | 你心里有点怕，想有人陪着说说话 | 你很害怕，没有安全感：话里发紧，想要有人在 |
  | `elation` | 你心情不错，话里带着轻快 | 你正高兴着，藏不住：语气上扬，爱接话 |
  | `play` | 你有点想逗人，话里带点玩笑 | 你玩心很重：爱开玩笑、接梗、故意逗对方 |

  四项负面情绪里只要有一项在 `mid` 或以上，`elation` 和 `play` 的那两行就不出现，所以这个块不会同时要求两件相反的事。
  这几行不看 affinity scope，两个来源里任何一个有内容，`[mood]` 就渲染。`emotional`、`erotic` 或 `drowsy` 语气的回复没有 `[mood]`，
  一行都不带；`mean` 的回合不带 `irritability` 那一行（见[冷战或心烦的时候](#冷战或心烦的时候)）。
- **回复长度。** `irritability` 或 `dejection` 为 `high` 时，`[reply_length]` 降一档，最低一档仍是最低。
- **语气的抽取。** 有两个读她的状态。`emotional` 抽取里的需求系数（×3，只乘一次）在 `emotional` 或 `indulgence` 为 `high` 时成立，
  `anxiety`、`dejection` 或 `fear` 为 `high` 时也成立。`irritability` 为 `high` 时，一个回合可能是 `mean`
  （见[冷战或心烦的时候](#冷战或心烦的时候)）。抽取的规则见
  [model-config.zh.md](model-config.zh.md#tones--聊天语气仅限-chat-任务)。
- **调用方**在 `body_state` 帧上拿到全部十项水平（`needs`，对象或 `null`）：就是回复写的时候用的那组。
  每个存状态的文字回合都发这一帧，幂等重放时重发（重放读那一行上存的状态，所以标签加上之后会带着它）；没配判官 prompt 时，只有 give 的余效在起作用才发，`needs` 为 `null`。
  `GET …/effects` 返回推到调用时刻的水平，第一次存下状态之前或没配判官 prompt 时为 `null`；
  它的 `changes_at` 给出这份响应下一次自己变化的时刻：某项水平的下一次变化、她睡眠的下一个边界、进行中事件的结束，或她下一次月经的开始（见[她的周期](#她的周期)）；`as_of` 是计算它的时刻，
  客户端据此把等待算成一段时长。水平的下一次变化按 15 分钟一步往前找，最多找 72 小时。见
  [消息流](api-reference.zh.md#post-compchatsession_idmessagestream)和
  [effects 路由](api-reference.zh.md#get-v2compsessionsession_ideffects)。
- **语音通话**把推到通话第一轮的水平冻结进 bootstrap 快照。四项需求整行渲染（没有上面那套节奏），成为 `[身体状态]` 块里的
  `此刻的需要：…`；情绪不给它的 prompt 加任何东西；每一轮的 `body_state` 帧带的都是冻结的水平，十项齐全。通话不改动它们；`high` 的 `indulgence`
  在整通电话里点名同一样东西：挑哪一样由快照的创建时刻推出。见
  [语音回合](api-reference.zh.md#post-compvoicesession_idturnstream)。
- **看不到的地方：**`/open` 开场白、事件消息、改图和群聊轮次。

engine 用到这份状态的地方有三处：事件抽取的权重（见[下文](#1-需求给种类加权)）、两个语气的抽取和回复长度。
没有任何 ghost 规则或图片规则读它。不想跟人打交道的角色不会因为规则更容易 ghost；判官被问到时看得到这些水平。

## 睡眠

角色卡的 `timezone` 是合法 IANA 时区的角色，按那个时钟每天睡六个小时。睡眠时段每次读取时由时钟算出；哪里都不存，
也不需要 LLM 判官。卡上没有合法的 `timezone`，她就不睡：请求里的 `user_timezone` 和默认时区（她的时钟在别处会退回到它们）都不算数。

| 卡上的 `chronotype` | 她的睡眠时段，按她的时钟 |
|---|---|
| 不写，或其他任何词 | 01:00 到 07:00 |
| `"nightowl"` | 04:00 到 10:00 |

`chronotype` 是[角色卡](eros-character/eros-character-v2.0.md)上的键，和 `timezone` 一样从 `art_metadata` 读。

**睡着。** 在睡眠时段里，下面两条同时成立的时刻，她是睡着的：

- 此前 30 分钟内没有用户消息发给她，她的任何一个 session 都算；
- 没有插曲在进行。背景（旅行、生病）不会让她醒着。

否则她醒着。聊到过了睡觉时间的对话会让她一直醒着，安静满 30 分钟她才睡着。插曲在时段里结束时，只要已经安静了那么久，
她从插曲结束起就睡着。

**对她状态的作用。** 在她睡着的各段时间里，心境回到静息值的速度是三倍，离开的时间不给 `social` 加东西，
对回复的等待也结束（见[回合之间的时间](#回合之间的时间)）。推算时，这些时间段是她的睡眠时段里、存下状态的那条消息 30 分钟之后的部分，
再去掉插曲。

**她睡着时来的消息。** 1:1 聊天回合的消息在她睡着时到达，会把她吵醒，这一回合和其他回合一样走完。判官不知道这件事，
所以睡眠不会多出一条通向沉默的路。

- **被吵醒的回合。** 吵醒她的那一回合算，同一串消息里跟在它后面的回合也算：每一条都在上一条之后 30 分钟以内，
  而且时钟还在睡眠时段里。在时段开始之前就聊起来的那一串不算：那场对话让她一直没睡。
- **那一行。** 被吵醒的回合里，回复的 prompt 在 `[now]` 里她的时钟下面带一行固定的话，回复就一直知道她那边是几点：

  ```
  现在是你睡觉的时间，你是被这条消息弄醒的：带着睡意
  ```

  每种语气的回复都带它，`emotional`、`erotic` 和 `drowsy` 也在内。
- **代价。** 在跑判官的部署里，一个睡眠时段里第一次被吵醒，给她的状态加 `irritability` +0.12；同一个时段里再被吵醒不加。
- **不加语气。** `drowsy` 还是原来的意思：她在用户身边睡醒后的第一条回复（见[她在你身边醒来的时候](#她在你身边醒来的时候)）。

**暂停的东西。**

- 她的时钟在睡眠时段里时，events 路由什么都不抽，不论她睡着还是被聊得没睡，返回 `{"event": null, "message": null}`；
  已经抽过的 `event_key` 重复请求时照样返回它的事件。已经在进行的插曲或背景照常继续。
- 被吵醒的回合里，她只可能提出一种请求，就是为了[出气](#出气)约上床：回合结束时其他种类都不检查（见[她什么时候提出](#她什么时候提出)）。冷战开始或结束的那次检查和其他回合一样照做。
  让她一直没睡的那场对话里的回合是普通回合。

群聊、语音通话和 `/open` 不看她的睡眠。

**调用方**从 `GET …/effects` 的 `sleep` 读到它：`{"asleep": bool, "until": timestamp}`，不睡觉的角色为 `null`。
睡着时，`until` 是她醒来的时刻，也就是睡眠时段的结束。醒着时，它是没有新事情发生的情况下她下一次睡着的时刻：
下一个睡眠时段的开始；已经在时段里时，则是最后一条消息之后 30 分钟和进行中插曲的结束这两者里较晚的那个。
`changes_at` 把它算在内。BYOC 角色的卡片在对话之外不打开，所以她的 `sleep` 为 `null`。

**不是 `napping` 事件。** `napping`（小睡）是一个生活事件：一到四小时的[离线类](#离线类)种类，和其他种类一样抽出来，
期间她不回复，事后会解释。她夜里的睡眠不是事件：没有行，一条消息就把它结束，这条消息和其他时候一样得到回应。
`asleep_together` 是两人一起睡着的那个事件（见[一起做的动作](#一起淋浴泡澡和蒸桑拿)）。她的就寝时间也决定她什么时候提出躺在一起睡觉：
只在她睡眠时段开始前一小时到开始后一小时之间（见[浪漫选择](#浪漫选择)）。

## 生活事件

### 类别

可抽取的事件共 91 种，每一种属于一个类别，类别决定它的形态：

| `category` | 形态 | 持续 | 类别权重 | 类别冷却 |
|---|---|---|---|---|
| `short` | 插曲 | 至多 1 小时 | 5 | 无 |
| `mid` | 插曲 | 至多 4 小时 | 4 | 无 |
| `body` | 背景 | 1 到 7 天 | 0.5 | 14 天 |
| `trip` | 背景 | 1 到 7 天 | 0.5 | 7 天 |

**插曲**是前台事件：她被叫去加班、前任发来消息、她在看书、在洗澡、没看手机。**背景**是持续数天的状态
（出差、生病），期间插曲照样会发生。有十三种插曲是[中景](#中景)：没有背景在进行时，它给后来的事让出前景，自己在后面继续。`period` 和 `period_scare` 仍属于各自的类别 `body` 和 `short`，
但进行期间两者都不算：它们是[她的周期](#她的周期)，自成一个槽位。两人开始一起做的事也自成一个槽位：[冷却期](#一起做的动作的冷却期)，期间什么都不抽。各种类、时长和含义见
[events 路由](api-reference.zh.md#post-v2compsessionsession_idevents)。每个种类的权重、冷却和时长区间在
`crates/eros-engine-core/src/events.rs` 的 `rule` 里，类别的数值在 `category_rule` 里。

时长写成区间的，在事件开始时按整小时均匀抽定。

另有六十八种永远不会被抽到：`taking_space`（说好暂时分开）、`fell_out`（为分开的事闹得不愉快）、`traveling_together`（和对方一起旅行）、`bathing_together`（和对方一起洗澡）、`on_a_date`（和对方约会）、`showering_together`（和对方一起淋浴）、`sauna_together`（和对方一起蒸桑拿），其余一起做的动作写入的五十八种，从 `using_toilet_together` 到 `hot_tub_together`（见[一起做的动作](#一起淋浴泡澡和蒸桑拿)），`formal_dinner_together`（和对方一起吃正式大餐，见[一起吃饭或吃正式大餐](#一起吃饭或吃正式大餐)），`custom_together`（和对方一起做一件事，见[用用户自己的话一起做](#用用户自己的话一起做)），以及 `taken_away`（被带走了，见[被捕](#被捕)）。
前两种属于已经退役的提出分开：engine 不再写入它们，它们只留在存量数据里（见[选择存在哪](#选择存在哪)）。
它们按形态是 `mid` 插曲，其中 `taking_space` 超出了这个类别的 4 小时：它持续 12 到 24 小时。
`traveling_together` 是 `trip` 类的背景，用户接受她的提议时由 engine 写入（见[一起去旅行](#一起去旅行)）；
`showering_together` 和 `bathing_together`，用户答应和她一起洗澡时由 engine 写入其中之一，两者机会均等（见[一起洗澡](#一起洗澡)），她答应用户的 `shower_together` 或 `bath_together` 时也会写入；
`sauna_together` 和其余五十八种，是她答应用户其余一起做的动作时由 engine 写入的（见[一起淋浴、泡澡和蒸桑拿](#一起淋浴泡澡和蒸桑拿)）。这些种类除 `asleep_together` 持续一到四小时外都是 30 分钟；除 `having_sex_together` 和 `asleep_together` 外都不是插曲，而是[冷却期](#一起做的动作的冷却期)。
`having_sex_together` 和 `asleep_together` 在用户答应她的 `sleep_together` 或 `fall_asleep_together` 时也会写入（见[浪漫选择](#浪漫选择)）；`eating_together` 在用户答应她的 `eat_together` 时也会写入；`body_washing_together` 和 `hot_tub_together` 在用户答应她的 `body_wash_together` 或 `hot_tub_together` 时也会写入（见[她提议更进一步](#她提议更进一步)）；
`formal_dinner_together` 只在用户答应她的 `formal_dinner` 时由 engine 写入（见[一起吃饭或吃正式大餐](#一起吃饭或吃正式大餐)），`custom_together` 在她答应用户的 `custom_together` 时由 engine 写入，两者也都是 30 分钟的冷却期；
`on_a_date` 是 1 或 4 小时的 `short` 插曲，她答应用户的约会邀约时由 engine 写入（见 [activities.zh.md](activities.zh.md#事件)）；
`taken_away` 是 12 小时的 `mid` 插曲，用户拒绝她的 `bail_out` 时由 engine 写入（见[被捕](#被捕)）。
这六十八种都没有抽取规则，调用方的 `kinds` 也拒绝它们。

### 抽取

抽取是输入加三个随机数（两段各一个，时长一个）的纯函数。

1. **资格。** 一个种类同时满足下面几条才有资格：
   - 调用方的 `kinds` 允许它（[见下](#调用方的-kinds)；不带表示全部 91 种）；
   - 它属于她的世界（见[下文](#她的世界)）；
   - `snowing` 还要她钟表上的月份是十二月、一月或二月，并且她的世界不是 `always_raining`（见[下文](#下雨和下雪)）；
   - `thundering` 还要她最新的事件是 `raining`，并且结束在一小时以内（见[下文](#下雨和下雪)）；
   - 过了它的门槛（见下）；`unwell` 的门槛读她的 `health`；
   - 它自己的冷却已过；
   - 它所属类别的冷却已过；
   - 离线类种类还要过了共享的离线冷却（见下）；
   - 背景规则允许它（见下）；
   - 抽取是在一件让得开的[中景](#中景)事件之上进行时，它不是中景种类，也不是会把那件事排除掉的背景；
   - 需要背景的种类（`got_lost`、`missed_ride`、两种赶路和交通工具），它的某个背景正在进行（见下）。
2. **类别。** 每个至少有一个合格种类的类别，权重是类别权重乘以角色系数。掷一次随机数，按累计权重选一个。
3. **种类。** 该类别里每个合格种类的权重是基础权重乘以它的各项[需求系数](#1-需求给种类加权)、
   `prefer_events` 系数、[关联系数](#关联系数)，少数种类再乘一个角色系数（[`is_virgin`](#角色设置)、
   [`homesick`](#角色设置)、[`sex_addict`](#角色设置)、[`hygienic`](#角色设置)、[`employed`](#角色设置)、[`moody`](#角色设置)、[`avoidant`](#角色设置)、[`outdoorsy`](#户外还是室内)、[`reading`、`narcissistic`、`fear_heat`、`sea_activities`、`water`、`tv`、`radio`、`loves_stealing` 和 `sentimental`](#角色设置)），或她的世界给的权重（见[世界规则](#世界规则)）。再掷一次，选一个。
4. **时长。** 固定时长照用；区间则掷出来。`period` 和 `period_scare` 的时长由[她的周期](#她的周期)决定。

没有合格种类就没有事件，响应是 `{"event": null, "message": null}`。只要有合格种类，抽取就一定得到事件。
她的一天有多热闹，取决于调用方什么时候来要，以及冷却。

因为分两段，一个类别的占比不取决于它里面有多少种类。四个类别都合格、角色没有任何设置时，一次抽取有一半落在
`short`，40% 落在 `mid`，`body` 和 `trip` 各 5%。没有合格种类的类别退出第一段，其余类别分掉它的权重。

### 同一时间一件插曲、一个背景

- 有插曲在进行时，完全不抽，连背景也不抽。进行中的 `period_scare` 不是插曲，什么都不挡（见[她的周期](#她的周期)）。
  只有一种例外：正在进行的是一件让得开的[中景](#中景)事件，而且它后面还没有别的事时，抽取照常。
- [一起做的动作的冷却期](#一起做的动作的冷却期)里，同样完全不抽。
- 有背景在进行时，不会抽第二个背景，插曲照抽；只是住院（`hospitalized`）和术后（`post_surgery`）期间，
  需要她出门活动的那几种不抽：`temp_work`、`police_encounter`、`animal_encounter`、`want_quarrel_stranger`、
  `scolded_by_stranger`、`hit_stranger`、`hit_superior`、`hit_client`、`got_hit_by_stranger`、`got_hit_by_superior`、
  `got_hit_by_client`、`working_out`、`on_the_way`、`in_battle`、`got_bumped`、`saw_bag`、`saw_clothes`、`out_shopping`、
  `bros_gathering`、`sis_gathering`、`admiring_scenery`、`admiring_art`、`watching_show`、`on_the_road`、`having_sex`、
  `bird_encounter`、`streaking`、`got_lost`、`drinking`、`smoking`、`smoking_weed`、`just_have_sex`。
  `traveling_together` 期间，不抽任何可能让她离线的种类，也不抽 `just_have_sex`：她和用户在一起。
- 她的经期里同样不抽背景，也不抽 `period_scare` 与 `pregnancy_scare`（见[她的周期](#她的周期)）。
- 有十二种是需要背景，而不是被背景排除。`got_lost` 和 `on_a_cruise` 只在 `short_trip`、`long_trip`、`hometown_visit` 或
  `traveling_together` 进行期间抽取，出差时和不在旅途中都不抽。`missed_ride`、`on_the_way`、`on_the_road`、`on_a_boat`、
  `on_a_bus`、`on_a_train`、`on_a_plane`、`driving`、`on_a_taxi` 和 `on_a_carriage` 在这几种或 `business_trip` 进行期间抽取。
- 她在等用户回答自己提出的某次生活选择时，同样完全不抽，角色的任何一个 session 都一样：这个请求本身就是前台戏，
  也免得一段离线时段在问话中间开始。带着已经抽过的 `event_key` 来重复调用，照样返回那个事件。
- 她有一场还没结算的约会时，不论正在进行还是已经结束，同样完全不抽，角色的任何一个 session 都一样：她正和用户在外面，
  或者已经回来、约会还没进她的记忆（见 [activities.zh.md](activities.zh.md#暂停的东西)）。重复的 `event_key` 照样返回它的事件。
- 会睡觉的角色，时钟在她的睡眠时段里时同样完全不抽，不论她睡着还是被聊得没睡（见[睡眠](#睡眠)）。重复的 `event_key` 照样返回它的事件。
- 一件插曲和一个背景可以同时进行。背景里抽到的插曲，是从背景里讲出来的。
- 这以角色实例为单位，跨它所有的 session：她只有一段人生。抽取会读该实例最近 90 天的事件，也就是最长的那个冷却；
  为了她的周期，还会读最新的一条 `period` 和一条 `period_scare`，不论多久以前。

写入时用同一条规则做原子检查：有插曲或冷却期在进行时不写入插曲；有任何事件在进行时不写入背景。进行中的
`period_scare` 两样都不算。让得开的[中景](#中景)事件不挡别的种类的插曲，也不挡不会把它排除掉的背景；它只挡第二件中景事件。

### 中景

十三种插曲是**中景**：她手上有这件事，但它占不满她的注意力。它们是 `temp_work`、八种[交通工具](#交通工具)、`watching_show`、
`want_to_go_out`、`want_to_go_home` 和 `breakup`。它们仍是插曲，抽取、门槛、冷却、时长和类别都和别的插曲一样。
中景事件排在前面还是后面，每次读取时从正在进行的行推出来，不存，也不改写任何一行。

| 种类 | 没有背景在进行 | 有背景在进行 |
|---|---|---|
| `temp_work` | 让得开 | 守在前景，按[交通工具](#交通工具)的规则 |
| `watching_show`、`want_to_go_out`、`want_to_go_home`、`breakup` | 让得开 | 普通的前景插曲 |
| 八种交通工具 | 守在前景（它们只在旅行中抽取） | 守在前景 |

**让得开。** 后来的事占了前景，中景事件就退到后面继续进行，到自己的 `ends_at` 才结束。后来的事是指：抽到的插曲、
一起做的事件（插曲或[冷却期](#一起做的动作的冷却期)）、用户答应她的请求时写入的事件，以及约会。这期间它在每个读取方那里读作背景：
判官的 `[近期事件]`、回复的 `正在经历`、合成器和服装管家的 `[此刻状态]`、场景任务、`GET …/effects` 的 `background_event`，
[剧本](#事件的剧本)的拍也按背景排在后面。后来的事先结束，它就回到前景。

```
- 正在经历：临时接到工作（约 3 小时后结束）；和对方一起散步（刚开始）
```

冷却期在开始那一回合之后不再列出，这一行就只剩 `临时接到工作`，和出差时只剩 `出差` 一样。
[故事导演和世界导演](#聊天之外)读的在途背景只认背景种类，退到后面的中景事件不算。
她的请求里读「有没有背景在进行」的那几条（`travel_together`、`eat_together`、`formal_dinner`）把退到后面的中景事件读作背景。

**它上面照常抽。** 让得开的中景事件在前景、后面还没有别的事时，抽取照常进行：插曲和背景都可以抽到，只是不抽别的中景种类，
也不抽本来会把它排除掉的背景，即 `temp_work` 或 `watching_show` 之上的 `hospitalized` 和 `post_surgery`；写入时同样不让这样的背景开始。
抽到的插曲占前景，它的提示以中景事件的状态开头，和背景期间抽到的插曲一样（见[她怎么讲出来](#她怎么讲出来)）：

| 种类 | 提示的开头 |
|---|---|
| `temp_work` | `你临时接到一份工作，正在处理` |
| `watching_show` | `你正在看一场演出` |
| `want_to_go_out` | `你正想出门走走` |
| `want_to_go_home` | `你正想回家` |
| `breakup` | `你刚和交往的人分手了` |

有别的事占了前景之后，和任何插曲进行期间一样不再抽。背景在它上面开始（抽到的，或被接受的 `travel_together`）时，它回到前景：
后面有了背景，它就不再让。

**守在前景。** 有背景在进行时，前景里的 `temp_work` 按[交通工具](#交通工具)的规则守着：

- 什么都不抽；
- `sex_together` 和 `custom_together` 交给判官，被接受时事件写在它旁边，只占一秒，不结束任何事件；
- 其余一起做的动作在判官之前被拒，哪条线都不降。

`temp_work` 还多两条，交通工具没有：两人一起开始的事都不该把这份工作顶掉。

- 约会邀约在判官之前被拒（见 [activities.zh.md](activities.zh.md#门槛)）；被拒的约会从不降档；
- 她那些被接受后会写入与用户一起的事件的请求先不提，等到让得开了再提：`sleep_together`（为了[出气](#出气)的也算）、
  `fall_asleep_together`、`bathe_together`、`body_wash_together`、`hot_tub_together`、`eat_together` 和 `formal_dinner`。
  不写入事件的请求（`confess`、`partner_up`、`propose`、`break_up`、`bail_out`）和 `travel_together` 照各自的条件提出。

另外四种中景种类在有背景时是普通的前景插曲：一起做的动作、约会或被接受的请求会结束它，它上面什么都不抽。交通工具从不退到后面。

**什么会结束它。** 让得开的中景事件不会被后来的事结束。此外：

- 不写入事件的接受（`confess`、`partner_up`、`propose`、`bail_out`）会结束她手上的插曲，但从不结束 `temp_work`，
  也不结束让得开的另外四种；
- `taken_away` 只在有背景在进行时结束 `temp_work`；没有背景时 `temp_work` 退到它后面。

### 冷却与上限

- **按种类。** 一个种类要等它最新一次事件*开始*后过了冷却才能再开始，不是结束后。冷却最短 12 小时
  （`showering`、`reading` 等），重的种类很长（打人与被打的六种 14 天、`breakup` 30 天、`hospitalized` 60 天、
  `post_surgery` 90 天）。四个 `trip` 种类自己没有冷却，由类别冷却管。
- **按类别。**`body` 每两周最多开始一次，`trip` 每周最多开始一次，不论具体是哪个种类。`short` 与 `mid` 没有。
- **离线类共享。** 任何一个离线类种类开始后的 12 小时里，所有离线类种类都没有资格，不论刚才是哪一个；
  各自的冷却照样适用。它限制她沉默的频率，就像类别冷却限制出行和身体状态的频率。
  `out_shopping` 只对被它带进离线的角色才算离线类种类。
- **按 key。** 同一个 session 里同一个 `event_key` 返回同一个事件，不抽取，也不生成。
- **不设总量上限。** engine 不限制调用方多久来要一次。频率由冷却加上调用方自己的策略决定。要生成消息的抽取会占一个
  单用户并发名额，所有 LLM 入口共用这个上限（到上限返回 `429`）。

### 门槛

门槛决定一个种类能不能被抽到。偏好和需求系数只改权重，不会绕过门槛。

| 种类 | 门槛 |
|---|---|
| `ex_message`、`breakup`、`ex_wants_back` | 亲密度档 2 及以上，并且卡上的 `is_virgin` 不为 `true`：她没谈过恋爱，也就没有前任（见[角色设置](#角色设置)） |
| `unwell` | `health` 为 `weak`；为 `normal` 时，要有一件指向它的先行事件在线：她的经期、被打的三种或 `got_bumped`（见[关联系数](#关联系数)）；为 `strong` 时从不 |
| `sudden_desire`、`just_have_sex` | 亲密度档 3 |
| `masturbating` | 角色的 `art_metadata.sex_addict` 为 `true`，并且亲密度档 3；在 `eros_first` 里不写的 `sex_addict` 读作 `true`（见[世界规则](#世界规则)） |
| `drinking`、`smoking`、`smoking_weed` | 角色的 `art_metadata.alcoholic`、`smoking`、`drug` 分别为 `true`；在 `drinkers` 里不写的 `alcoholic` 读作 `true`（见[世界规则](#世界规则)） |
| `got_lost`、`on_a_cruise` | 有 `short_trip`、`long_trip`、`hometown_visit` 或 `traveling_together` 正在进行（见[上文](#同一时间一件插曲一个背景)） |
| `missed_ride`、`on_the_way`、`on_the_road`、`on_a_boat`、`on_a_bus`、`on_a_train`、`on_a_plane`、`driving`、`on_a_taxi`、`on_a_carriage` | 有 `business_trip`、`short_trip`、`long_trip`、`hometown_visit` 或 `traveling_together` 正在进行 |
| `snowing` | 她钟表上的月份是十二月、一月或二月，并且她的世界不是 `always_raining`（见[下雨和下雪](#下雨和下雪)） |
| `thundering` | 她最新的一条事件（不论哪个种类）是 `raining`，并且在这次抽取之前不超过 1 小时内结束（见[下雨和下雪](#下雨和下雪)） |
| `strip`、`streaking` | 亲密度档 3，且会话最新记录的 `affinity_scope` 性向相容（scope 里有暧昧感轴）；没有记录算不相容 |
| `saw_bag`、`saw_clothes`、`doing_makeup`、`changing_clothes` | 角色的 `art_metadata.gender` 为 `"female"` |
| `period` | 她有月经（见 [`period`](#角色设置)），并且这个实例还没有 `period`（见[她的周期](#她的周期)） |
| `want_to_quit_job` | 角色的 `art_metadata.employed` 不为 `"free"` |
| `period_scare` | 她有月经，亲密度档 2 及以上，并且她下一次月经在三天内就该来（见[她的周期](#她的周期)） |
| `pregnancy_scare` | 角色的 `art_metadata.gender` 为 `"female"`，她不是机器（`art_metadata.species` 为 `"robot"` 或 `"android"`），并且亲密度档 3 |
| `using_toilet` | 她不是机器，而且她的世界有厕所：除 `no_toilets` 外的每个世界（见[世界规则](#世界规则)） |
| `raining`、`snowing`、`thundering`、`want_to_see_sea` | 她的世界不是 `undersea`（见[世界规则](#世界规则)），`snowing` 和 `thundering` 另有上面各自的门槛 |
| `gaming` | 角色的 `art_metadata.gaming` 不为 `"none"` |
| `having_sex` | 角色的 `art_metadata.sex_addict` 为 `true`；在 `eros_first` 里不写的键读作 `true` |
| `away_from_phone`、`busy`、`in_battle`、`napping`、`bros_gathering`、`sis_gathering`、`having_sex`，以及女性角色的 `out_shopping` | ghost 保护允许（见[下文](#离线类)） |

`just_have_sex` 只看档位：它和 `strip` 不同，不查性向是否相容。

`out_shopping` 和两个聚会没有性别门槛：谁会因此离线、为什么两种性别都会抽到两个聚会，见
[逛街与聚会](#逛街与聚会)。

档位（1 到 3）读自该 session 的好感度，和聊天回合一样先做时间衰减；见 [affinity-model.zh.md](affinity-model.zh.md)。

### 角色设置

角色 genome 的 `art_metadata` 里有五十四个键，由 engine 读取，由写角色的人填写，和 `gender`、`birthday`、
`timezone` 放在一起：

| 键 | 取值 | 效果 |
|---|---|---|
| `prefer_events` | `mid` 种类的数组 | 列出的种类在 `mid` 内权重为 3 倍 |
| `health` | `"weak"`、`"normal"`（默认）、`"strong"` | `body` 类别权重分别为 2 倍、1 倍、一半；她的月经分别持续 5、3、1 天（见[她的周期](#她的周期)）。`unwell` 跟着它走：`weak` 的角色平时就会抽到；`normal` 的只在她的经期、被打或被擦撞[在线](#关联系数)期间抽到；`strong` 的从不（见[门槛](#门槛)）。为 `weak` 时，抽烟、喝酒、用大麻或带 `fkk` 一起做过什么之后，`unwell` 的权重为 3 倍（见[关联系数](#关联系数)） |
| `prefer_trip` | `true`、`false`（默认） | `trip` 类别权重为 3 倍 |
| `homesick` | `true`、`false`、不写（默认） | `trip` 内部：`true` 时 `hometown_visit` 3 倍、`short_trip` / `long_trip` 三分之一；`false` 时 `hometown_visit` 三分之一；`business_trip` 是工作，两种情况都不动 |
| `is_virgin` | `true`、`false`（默认） | 她还是处女期间，`having_sex` 在 `mid` 内、`just_have_sex` 在 `short` 内权重为五分之一。卡上为 `true` 还表示她没谈过恋爱：她从不抽到 `ex_message`、`breakup` 和 `ex_wants_back`（见[门槛](#门槛)）。卡上为 `true` 时，chemistry 在档 4 以下她的回复不会用 `erotic` 语气（见[她想要你的时候](#她想要你的时候)）；不戴套的 `sex_together`，她三次里两次在判官之前就拒绝，除非 `risky` 是 `love`（见[激情组](#激情组)） |
| `sex_addict` | `true`、`false`、不写（默认） | `short` 内部：`true` 时 `sudden_desire`、`strip`、`streaking` 与 `just_have_sex` 3 倍，`false` 时三分之一；它们的门槛两种情况都照旧。只有 `true` 才会抽到 `having_sex` 和 `masturbating`。`true` 还让她日常的回合有八分之一的机会用 `erotic` 语气（见[她想要你的时候](#她想要你的时候)）。在 `eros_first` 里不写的键读作 `true`（见[世界规则](#世界规则)） |
| `hygienic` | `true`、`false`、不写（默认） | `short` 内部：`true` 时 `showering`、`bathing`、`want_hot_spring` 与 `want_sauna` 3 倍，`false` 时三分之一；`false` 也让她从不提出[一起洗澡](#一起洗澡)。在 `outbreak` 里不写这个键读作 `true`（见[世界规则](#世界规则)） |
| `employed` | `"free"`、`"part_time"`（默认）、`"full_time"` | 她的一天有多少是工作：`temp_work`、`business_trip`，以及点名上级或客户的八种（见[冲突的对象](#冲突的对象)）在各自类别内分别为三分之一、1 倍、3 倍；`free` 的角色不会抽到 `want_to_quit_job`；其他值按 `part_time` 读。`full_time` 还表示她有事业心：`tones.focused` 大于 0 时，可以抽语气、不在上班、也没有插曲在进行的回合，有八分之一用 `focused` 语气，`avoidant` 也为 `true` 时是四分之一（见[上班时](#上班时)） |
| `outdoorsy` | `"outdoor"`、`"neutral"`（默认）、`"indoor"` | 每个类别内部：`outdoor` 时户外种类 3 倍、室内种类三分之一，`indoor` 反过来；中性种类不动（见[下文](#户外还是室内)）。为 `outdoor` 或 `indoor` 时，户外组的每个一起做的动作在判官之前掷的是它，排在动作自己的键后面（见[她爱什么、不爱什么](#她爱什么不爱什么)）；其他值按 `neutral` 读 |
| `moody` | `true`、`false`、不写（默认） | 各自类别内部：`true` 时十三种冲突类种类（见[冲突的对象](#冲突的对象)）3 倍，`false` 时三分之一；`got_bumped` 是意外，不动；不是布尔值的按不写读。`tones.emotional` 大于 0 时，它还和 `sentimental` 一起决定日常回复用 `emotional` 语气的频率（见[聊天语气](model-config.zh.md#tones--聊天语气仅限-chat-任务)）；`tones.mean` 大于 0 时，为 `true` 的角色光凭 `high` 的 `irritability` 就可能让一个回合用 `mean` 语气（见[冷战或心烦的时候](#冷战或心烦的时候)） |
| `setting` | `"modern"`（默认）以及另外八十三个（见[她的世界](#她的世界)），或由其中几个组成的数组，最多五个地点、八个前提 | 她生活的世界（见[下文](#她的世界)），或她同时生活的几个世界：各世界的清单合并，其中一个成员的禁令对全部成立（见[多个世界](#多个世界)）：她的世界没有的种类不会被抽到；用户的 `fight_together`、`cycle_together`、`disco_together`、`hot_tub_together`、`view_house_together`、`high_speed_rail_together`、`internet_cafe_together` 和 `buy_car_together`，她的世界没有对应的事件时她拒绝（见[一起做的动作](#一起淋浴泡澡和蒸桑拿)）。`"unclothed"` 里她在每张图、每条回复里都什么都没穿，并拒绝用户的 `ask_wear`、`strip`、`ask_strip` 和送衣服的 `gift`（见[没有衣服的世界](#没有衣服的世界)）；`"battle_maidens"` 里中性的 `naturism` 读作 `love`，并肩作战或切磋会撕破她的衣服（见[美斗士的世界](#美斗士的世界)）；`"no_toilets"` 没有厕所，`"undersea"` 没有天气，也没有海可看，`"no_firearms"` 和 `"atlantis"` 拒收递来的武器，`"outbreak"`、`"boom_years"`、`"body_cult"`、`"drinkers"` 和 `"eros_first"` 各把一个角色卡键读成自己的样子，`"jianghu"` 也是，`"crime_city"` 读两个，`"uncanny_powers"`、`"crime_city"` 和 `"jianghu"` 不管叠在哪个地点上都带来 `fighting_together`，`"no_underwear"`、`"no_outerwear"` 和 `"leaf_clothes"` 排除一部分 `ask_wear` 款式，`"always_raining"`、`"artists"` 和 `"no_contraception"` 给种类加权，`"no_contraception"` 还把每个 `sex_together` 按戴套收下，nature 大类的地点或 `"nature"` 改变她的穿着，并给她的回复 prompt 加一句（见[世界规则](#世界规则)）；其他值按 `modern` 读 |
| `species` | 任意词 | `"robot"` 和 `"android"` 是机器：她没有月经，不会抽到 `pregnancy_scare`、`using_toilet`，也拒绝用户的 `toilet_together`（见[一起做的动作](#一起淋浴泡澡和蒸桑拿)）。`"human"` 以外的其他词让她没有月经，除非 `period` 为 `true`；抽取的其余部分不受影响。这个词对 prompt 的作用见 [eros-character-v1.1.md](eros-character/eros-character-v1.1.md) |
| `period` | `true`、`false`、不写（默认） | 她有没有月经（见[她的周期](#她的周期)）。不写时，人类女性（`species` 不写、留空或为 `"human"`）有，其他物种的女性没有。`true` 或 `false` 对不是机器的女性说了算；机器，以及 `gender` 不是 `"female"` 的角色，一律没有 |
| `smoking`、`alcoholic`、`drug`、`coffee`、`gluttony`、`sugar`、`salty`、`spicy`、`hotpot`、`ice`、`milk_tea`、`cooking` | 各为 `true`、`false`、不写（默认） | 她抽不抽烟、喝不喝酒、用不用大麻、喝不喝咖啡、贪不贪吃（`false` 表示她忌口）、爱不爱吃甜、口味重不重咸、爱不爱吃辣、爱不爱吃火锅、爱不爱吃冰的、爱不爱喝奶茶、爱不爱下厨：决定 `indulgence` 静息在哪、回来得多快（见[回合之间的时间](#回合之间的时间)）、`high` 的 `indulgence` 在回复里点名什么，以及她怎么对待递来的这样东西（`sugar` 对应 `dessert`；`ice` 对应 `ice_treat`；`milk_tea` 对应 `milk_tea`；`salty`、`spicy`、`cooking` 不对应任何物品）、怎么对待用户请她一起抽烟、抽大麻、喝酒、吃火锅、下厨、烧烤或吃海鲜，以及用户请她吃饭、喝奶茶或让她请客（见下）；`smoking`、`alcoholic`、`drug` 为 `true` 时，她才会抽到 `smoking`、`drinking`、`smoking_weed`；`gluttony` 或 `cooking` 为 `true` 时，`high` 的 `indulgence` 会让她想和对方一起吃饭（见[一起吃饭或吃正式大餐](#一起吃饭或吃正式大餐)）。在 `drinkers` 里不写的 `alcoholic` 读作 `true`（见[世界规则](#世界规则)） |
| `diet` | `true`、`false`、不写（默认） | `true`：她在节食，递来的 `food`、`cuisine`、`dessert` 或 `ice_treat`，`hotpot_together`、`cook_together`、`bbq_together`、`seafood_together`，以及 `treat_meal` 或 `ask_treat_meal`，要过习惯那一掷（见下），不管其他键怎么写；`milk_tea` 不管是递来的还是请客的，都和所有饮品一样不受影响。它不是习惯：不影响 `indulgence`，也不会被点名 |
| `dance`、`naturism`、`risky`、`bet` | 各为 `"love"`、`"neutral"`（默认）、`"dislike"`；其他值按 `neutral` | 她怎么对待一支舞、天然组的一起做的动作或 `underwear`（`underwear` 键为 `neutral` 时）、`towel`、`leaves`、`leaf`、`foam`、`naked_apron` 的 `ask_wear`，以及刺激组的一起做的动作、冲浪、玩帆板或水肺潜水（`sea_activities` 和 `outdoorsy` 都为 `neutral` 时）、`topless` 的 `ask_wear` 或打赌：打赌在 `bet` 不是 `neutral` 时读 `bet`，并肩作战和切磋在 `fighting` 不是 `neutral` 时读 `fighting`，否则读 `risky`；打麻将和打扑克只读 `bet`，而且只在它不是 `neutral` 时读（见[她爱什么、不爱什么](#她爱什么不爱什么)）；不戴套的 `sex_together` 也读 `risky`，和 `is_virgin` 合起来算（见[激情组](#激情组)）。在 `crime_city` 里，`neutral` 或不写的 `risky` 读作 `love`（见[世界规则](#世界规则)）。生活事件不读它们。`dance`、`naturism`、`risky` 不进任何 prompt；`bet` 给她的回复 prompt 加一句（见[角色卡](eros-character/eros-character-v2.0.md#the-trait-sentences)） |
| `reading` | `"love"`、`"neutral"`（默认）、`"dislike"`；其他值按 `neutral` | `mid` 内部：`love` 时 `reading` 3 倍，`dislike` 时三分之一。`love` 和 `dislike` 各给她的回复 prompt 加一句 |
| `narcissistic` | `true`、`false`、不写（默认） | `short` 内部：`true` 时 `taking_selfie` 3 倍，并给她的回复 prompt 加一句 |
| `fear_heat` | `true`、`false`、不写（默认） | `short` 内部：`true` 时 `want_hot_spring` 与 `want_sauna` 三分之一，她就很少主动想要自己随后会推掉的东西：用户请她蒸桑拿、泡温泉、晒日光浴和吃火锅，她三次里拒绝两次（见[她爱什么、不爱什么](#她爱什么不爱什么)）。它给她的回复 prompt 加一句，[服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)也读它 |
| `fear_cold` | `true`、`false`、不写（默认） | 没有事件读它。`true` 时用户请她滑雪，她三次里拒绝两次（见[她爱什么、不爱什么](#她爱什么不爱什么)）；engine 让她在陆地上光着身子时，她身上留着一件外套，`unclothed` 除外（见[那件外套](#那件外套)）；它给她的回复 prompt 加一句，服装管家也读它 |
| `loves_money` | `true`、`false`、不写（默认） | 没有事件读它。`true` 时，`tip` 或递来的贵重物品，她三次里有两次在判官之前就收下；用户的 `ask_treat_meal` 和 `ask_treat_milk_tea`，她三次里拒绝两次（见[她爱什么、不爱什么](#她爱什么不爱什么)）；并给她的回复 prompt 加一句。在 `boom_years` 里不写这个键读作 `true`（见[世界规则](#世界规则)） |
| `gaming` | `"nintendo"`、`"microsoft"`、`"sony"`、`"arcade"`、`"retro"`、`"none"`、不写（默认）；其他值按不写读 | `mid` 内部：五个平台之一时 `gaming` 3 倍；`none` 时不管请求的 `kinds` 或她的 `prefer_events` 怎么写，都不会抽到它（见[门槛](#门槛)）。`internet_cafe_together` 在判官之前掷的也是它：五个平台读作 `love`，`none` 读作 `dislike`（见[她爱什么、不爱什么](#她爱什么不爱什么)）。每个取值各给她的回复 prompt 加一句。这个事件的提示不点名平台，也只在有它的世界里抽到（见[她的世界](#她的世界)） |
| `love_animal` | `"dog"`、`"cat"`、`"cow"`、`"sheep"`、`"chicken"`、`"bird"`、`"penguin"`、`"monkey"`、`"human"`、`"none"`、`"scare"`、不写（默认）；其他值按不写读 | `short` 内部：前八个之一时 `animal_encounter` 3 倍，`bird` 时 `bird_encounter` 也 3 倍；`human`、`none`、`scare` 不改权重。哪个取值都不给这两个事件设门槛：怕动物的角色照样会遇到动物。每个取值各给她的回复 prompt 加一句；两个事件的提示都不点名动物 |
| `carsick` | `true`、`false`、不写（默认） | 不改任何事件的权重。`true` 时 `on_a_bus`、`on_a_taxi` 和 `on_a_carriage` 的提示末尾多一句（见[交通工具](#交通工具)），并给她的回复 prompt 加一句 |
| `avoidant` | `true`、`false`、不写（默认）；不是布尔值的按不写读 | 她的依恋类型：`true` 回避型，`false` 焦虑型，不写为安全型。`mid` 内部：`true` 时 `bros_gathering` 和 `sis_gathering` 各 3 倍，`false` 和不写不动（见[逛街与聚会](#逛街与聚会)）。它决定她的 `confess`、`partner_up` 和 `propose` 数几个被判官评过的回合，以及几个回合结束冷战（见[她的依恋类型](#她的依恋类型)），`true` 还让她不在上班时更常用 `focused` 语气（见[上班时](#上班时)）；`true` 和 `false` 各给她的回复 prompt 加一句 |
| `underwear` | `"love"`、`"neutral"`（默认）、`"dislike"`；其他值按 `neutral` 读 | 没有事件读它。为 `love` 或 `dislike` 时，`underwear` 或 `lingerie` 的 `ask_wear` 在判官之前掷的就是它（见[她爱什么、不爱什么](#她爱什么不爱什么)）；两者各给她的回复 prompt 加一句，[服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)也读它。在 `no_underwear` 里，这两种请求在掷骰之前就被世界拒掉，服装管家和她的回复 prompt 都不读这个键（见[世界规则](#世界规则)） |
| `fighting`、`camping` | 各为 `"love"`、`"neutral"`（默认）、`"dislike"`；其他值按 `neutral` 读 | 没有事件读它们。为 `love` 或 `dislike` 时，`fight_together` 和 `spar_together` 在判官之前掷的是 `fighting`，代替 `risky`；`camp_together` 掷的是 `camping`（见[她爱什么、不爱什么](#她爱什么不爱什么)）。`love` 和 `dislike` 各给她的回复 prompt 加一句 |
| `decorum` | `"love"`、`"neutral"`（默认）、`"dislike"`；其他值按 `neutral` 读 | 事件的抽取不读它。`love` 让她在 `doing_makeup` 进行期间照常穿着，其他取值时她的衣服解开一半（见[化妆与换衣服](#化妆与换衣服)）；`love` 和 `dislike` 各给她的回复 prompt 加一句，服装管家也读它们 |
| `music_taste` | 自由文本；留空按不写读 | 事件的抽取不读它。它给她的回复 prompt 加一句；`singing_together` 或 `disco_together` 进行期间，`正在经历` 里的那一项带上它（见[持续期间](#持续期间)） |
| `lucky` | `true`、`false`、不写（默认）；不是布尔值的按不写读 | `short` 内部：`true` 时三种倒霉事 `got_bumped`、`got_lost` 和 `missed_ride` 的权重是三分之一，`false` 时 3 倍；它们的门槛不变。`true` 和 `false` 各给她的回复 prompt 加一句。它不决定任何输赢：打赌、挑战、麻将和扑克都没有赢家 |
| `loves_stealing` | `true`、`false`、不写（默认） | `short` 内部：`true` 时 `police_encounter` 3 倍，而且这样的事件每三次里有一次通过被捕那一掷，其余条件也满足时，她被捕并请用户保释（见[被捕](#被捕)）。`true` 时用户的 `commit_crime_together` 三次里有两次她在判官之前就答应，不管 `risky` 怎么写（见[她爱什么、不爱什么](#她爱什么不爱什么)），并给她的回复 prompt 加一句。在 `crime_city` 里读作 `true`，除非卡上写了 `false`（见[世界规则](#世界规则)） |
| `sea_activities` | `"love"`、`"neutral"`（默认）、`"dislike"`；其他值按 `neutral` 读 | 各自类别内部：`love` 时 `want_to_see_sea`、`on_a_boat` 和 `on_a_cruise` 3 倍，`dislike` 时三分之一。为 `love` 或 `dislike` 时，`surf_together`、`windsurf_together` 和 `scuba_dive_together` 在判官之前掷的是它，排在 `outdoorsy` 和 `risky` 前面（见[她爱什么、不爱什么](#她爱什么不爱什么)）。`love` 和 `dislike` 各给她的回复 prompt 加一句 |
| `water` | `"love"`、`"neutral"`（默认）、`"dislike"`；其他值按 `neutral` 读 | `short` 内部：`love` 时 `want_to_play_water` 和 `want_to_swim` 3 倍，`dislike` 时三分之一。为 `love` 或 `dislike` 时，`swim_together` 在判官之前掷的是它（见[她爱什么、不爱什么](#她爱什么不爱什么)）。`love` 和 `dislike` 各给她的回复 prompt 加一句 |
| `tv`、`radio` | 各为 `"love"`、`"neutral"`（默认）、`"dislike"`；其他值按 `neutral` 读 | `short` 内部：`love` 时 `watching_tv`（`tv`）或 `listening_to_radio`（`radio`）3 倍，`dislike` 时三分之一（见[电视、广播和报纸](#电视广播和报纸)）。`love` 和 `dislike` 各给她的回复 prompt 加一句 |
| `jewelry` | `"love"`、`"neutral"`（默认）、`"dislike"`；其他值按 `neutral` 读 | 没有事件读它。为 `love` 或 `dislike` 时，递来的 `jewelry`、`necklace` 或 `gem` 在判官之前掷的是它，排在 `loves_money` 前面；`necklace` 或 `earrings` 的 `ask_wear_accessory` 掷的也是它（见[她爱什么、不爱什么](#她爱什么不爱什么)）。`love` 和 `dislike` 各给她的回复 prompt 加一句 |
| `children` | `"love"`、`"neutral"`（默认）、`"dislike"`；其他值按 `neutral` 读 | 她喜不喜欢小孩。没有事件读它，也不掷骰：`love` 和 `dislike` 各给她的回复 prompt 加一句 |
| `sentimental` | `true`、`false`、不写（默认） | 只有 `true` 算数：她容易被触动。`mid` 内部 `pondering_life` 3 倍；`tones.emotional` 大于 0 时，日常回复用 `emotional` 语气的机会是 3 倍，和 `moody: true` 同时成立也只乘一次（见[聊天语气](model-config.zh.md#tones--聊天语气仅限-chat-任务)）；并给她的回复 prompt 加一句。它不改冲突类种类的权重，也不管 `mean` 语气 |
| `loyal` | `true`、`false`、不写（默认） | 没有事件的权重读它。`true` 且 `fighting` 为 `neutral` 时，用户的 `fight_together` 三次里有两次她在判官之前就答应，不管 `risky` 怎么写（见[她爱什么、不爱什么](#她爱什么不爱什么)），并给她的回复 prompt 加一句。在 `jianghu` 里读作 `true`，除非卡上写了 `false`（见[世界规则](#世界规则)） |
| `chronotype` | `"nightowl"`；不写（默认）或其他任何词是普通作息 | 她睡卡上时钟的哪六个小时：01:00 到 07:00，夜猫子是 04:00 到 10:00，也随之决定她在哪几个小时提出躺在一起睡觉（见[浪漫选择](#浪漫选择)）。卡上没有合法的 `timezone` 时它什么都不做，有了 `timezone` 她才会睡觉（见[睡眠](#睡眠)）。没有事件的抽取读它，它也不进任何 prompt |

`prefer_trip` 管她动不动，`homesick` 管她动起来往哪去。两者都为 `true` 的空姐角色经常出行、照常出差，
放假回家而不是去别处。

抽取看到的「是否处女」是推导出来的：卡上写了 `is_virgin`，并且这个实例从来没有过 `having_sex`、`just_have_sex` 或 `having_sex_together` 事件。
其中任何一种的第一条行写下之后就不再是了，不需要任何写入：下一次抽取读到那一行就行。她在约会里答应的 `sex_together` 不写行，所以不改变这一点。这个键不进任何
prompt；她是什么样的人由写角色的人写进人设，和其他人设事实一样。`sex_addict` 同样不进任何 prompt。`erotic` 语气读的是卡上的 `is_virgin` 本身，不是这个推导出来的结果（见[她想要你的时候](#她想要你的时候)）；前任那三种的门槛也只读卡：和用户的第一次不会让她多出一个前任。

`hygienic`、`employed`、`outdoorsy` 和 `moody` 也不进任何 prompt，而且不算习惯：它们不影响 `indulgence`。`hygienic` 和 `moody` 各是单独的一个系数，
和同一种类上的需求系数相乘。`employed` 不动 `busy` 和 `in_battle`，也不改任何冷却或时长。`reading`、`narcissistic`、
`fear_heat`、`gaming`、`love_animal`、`sea_activities`、`water`、`tv`、`radio`、`loves_stealing` 和 `sentimental` 合起来再算一个系数，`lucky` 自己又是一个，都和其余的相乘：`hygienic` 与 `fear_heat` 都为 `true` 的角色，`want_hot_spring` 和
`want_sauna` 的权重与两者都没有的角色一样。它们不改任何冷却或时长；除了 `gaming` 的 `none`，也不改任何门槛。

#### 户外还是室内

每种插曲要么在户外，要么在室内，要么中性；对插曲，`outdoorsy` 只读这一点。户外指露天：商店、教室、办公室、美术馆都不算户外。

| 场所 | `short` | `mid` |
|---|---|---|
| 户外 | `police_encounter`、`animal_encounter`、`on_the_way`、`got_bumped`、`admiring_scenery`、`bird_encounter`、`want_to_see_sea`、`want_hot_spring`、`want_to_play_water`、`got_lost`、`missed_ride`、`want_quarrel_stranger`、`scolded_by_stranger`、`hit_stranger` | `on_the_road`、`on_a_boat`、`on_a_cruise`、`on_a_bus`、`on_a_train`、`on_a_plane`、`driving`、`on_a_taxi`、`on_a_carriage`、`want_to_go_out`、`got_hit_by_stranger` |
| 室内 | `showering`、`bathing`、`admiring_art`、`want_sauna`、`using_toilet`、`want_quarrel_superior`、`want_quarrel_client`、`scolded_by_superior`、`scolded_by_client`、`hit_superior`、`hit_client`、`doing_makeup`、`changing_clothes`、`creating`、`watching_tv` | `reading`、`gaming`、`want_to_go_home`、`got_hit_by_superior`、`got_hit_by_client` |
| 中性 | 其余 `short` 种类，性相关的种类、`streaking`、`want_quarrel`、`raining`、`thundering`、`snowing` 与 `flash_of_inspiration` 都在其中 | 其余 `mid` 种类 |

可能让她离线的种类（`napping`、`in_battle`、`busy`、`away_from_phone`、`out_shopping`、两个聚会、`having_sex`）一律中性，
所以 `outdoorsy` 不会改变她联系不上的频率。它和同一种类上的其他系数相乘，不改门槛、冷却、时长，也不改各类别出现的比例。

`outdoorsy` 还管户外组的一起做的动作：那是判官之前的另一掷，按动作的分组读，和这里的场所无关（见[她爱什么、不爱什么](#她爱什么不爱什么)）。

读取是宽松的。类型不对的值按没写处理；`prefer_events` 里不是已知 `mid` 种类的条目被丢掉，其余保留。
`health` 缩放整个 `body` 类别，也决定她的月经持续多久；抽取给她的第一次月经之后，其余的都按[她的周期](#她的周期)来。
`prefer_trip` 提高的是出行的概率，不是频率：每周一次的类别冷却对它同样适用。

十二个习惯键通过 `indulgence` 静息在哪、回来得多快影响抽取（见[回合之间的时间](#回合之间的时间)），其中三个（`smoking`、`alcoholic`、`drug`）还是习惯类事件的门槛（见[下文](#迷路习惯与性)）。判官的角色块（`[角色人格]`）不列它们，所以她不会每一轮都提烟、酒、大麻、咖啡或吃的；
希望这些习惯带进她说话的角色，要在人设里自己写明。没有哪个习惯键给她的回复 prompt 加句子。engine 从不写这些键。

**递来她不用的东西。** 一轮的动作是 `give`，递的是 `cigarette`、`alcohol`、`herb`、`coffee`、`cuisine`、`dessert`、`ice_treat` 或 `milk_tea`，而对应的键（`smoking`、`alcoholic`、`drug`、`coffee`、`gluttony`、`sugar`、`ice`、`milk_tea`）
为 `false` 时，或者她的 `diet` 为 `true` 而递的是 `food`、`cuisine`、`dessert` 或 `ice_treat` 时，engine 在判官运行之前掷一次。节食单独说了算：
`gluttony`、`sugar` 或 `ice` 为 `true` 也不豁免一道菜、一份甜点或一份冰品；不管哪条理由成立，一轮只掷一次。`soup` 和所有饮品（包括 `milk_tea`）不受节食影响。三次里有一次，这一轮照常进行。其余情况她这一次不收：

- 规则或掷骰已经定了的动作不问判官；
- 生效的回应是 `refuse`，没有 LLM 判官时也一样。

此后它就是一次普通的拒绝：`action_response` 帧和存下的 `response` 都是 `refuse`，这次 give 不留余效，bond 线最多降一档
（见[被拒绝的动作](affinity-model.zh.md#被拒绝的动作)），回复也按拒收来写。
习惯键为 `true` 或不写时从不掷，`diet` 为 `false` 或不写时也不掷，其他物品也不掷。被重新驱动的回合会重新掷一次。

`smoke_together`、`smoke_weed_together` 或 `drink_together` 也这样掷，按一次给 1 份 `cigarette`、`herb` 或 `alcohol` 的 give，
看 `smoking`、`drug` 或 `alcoholic` 键；`treat_meal`、`ask_treat_meal`、`bbq_together` 或 `seafood_together` 按一次给 1 份 `cuisine` 的 give，看 `gluttony` 和 `diet`；`treat_milk_tea` 或 `ask_treat_milk_tea` 按一次给 1 份 `milk_tea` 的 give，看 `milk_tea` 键，节食不管它；`hotpot_together` 看 `hotpot` 键、`diet` 和 `fear_heat`，`cook_together` 看 `cooking` 键和 `diet`（`gluttony` 两个都不管）；`ask_treat_meal` 或 `ask_treat_milk_tea` 还看 `loves_money`。不管几条理由成立都只掷一次（见[她爱什么、不爱什么](#她爱什么不爱什么)）。被拒时降一档的是 chemistry 线，不是 bond；
但 `smoke_weed_together` 是刺激组动作，被拒时降 bond。其他动作都不掷。

### 关联系数

她的一天是连着的：一件**在线**的事件会让生活里跟在它后面的种类更容易抽到。先行事件在进行中，或结束后
48 小时内，算在线。抽取第二段里，每有一个指向它的、不同种类的在线先行事件，该种类权重乘 3；两个就是 9 倍。
这个系数不解除门槛（在线的 `sick` 只在[她的周期](#她的周期)允许抽 `period_scare` 时提高它），不碰第一段，也不缩短冷却。

| 在线的先行事件 | 权重乘 3 的种类 |
|---|---|
| `ex_message`、`sudden_desire`、`strip` | `having_sex`、`just_have_sex` |
| `sudden_desire` | `strip`、`masturbating` |
| `sick` | `period_scare` |
| `having_sex`、`just_have_sex`、`having_sex_together` | `pregnancy_scare` |
| `business_trip` | `on_the_way`、`busy`、`temp_work` |
| `short_trip`、`long_trip`、`hometown_visit`、`traveling_together` | `on_the_road`、`admiring_scenery`、`taking_selfie` |
| `hometown_visit` | `bros_gathering`、`sis_gathering` |
| `hospitalized`、`post_surgery` | `reading`、`gaming`、`watching_tv`、`listening_to_radio`、`reading_newspaper` |
| 她的经期：`period` 那一行，或[她的周期](#她的周期)推导出的经期 | `unwell` |
| `got_hit_by_stranger`、`got_hit_by_superior`、`got_hit_by_client`、`got_bumped` | `unwell` |
| `working_out` | `showering`、`bathing` |
| `ex_message`、`breakup` | `ex_wants_back` |
| `scolded_by_superior`、`scolded_by_client`、`temp_work` | `want_to_quit_job` |
| `breakup`、`want_quarrel`、`want_quarrel_stranger`、`want_quarrel_superior`、`want_quarrel_client`、`want_to_quit_job` | `pondering_life` |
| `pondering_life` | `want_to_see_sea` |
| `raining` | `thundering` |
| `flash_of_inspiration` | `creating` |

她下一次月经该来之前的三天里，若有 `having_sex`、`just_have_sex` 或 `having_sex_together` 开始，`period_scare`
的权重也乘 3，不论几次都只乘一次（见[她的周期](#她的周期)）。

[她的排卵日](#她的排卵日)里，`sudden_desire` 的权重乘 3。这三种里有一种在那一天开始过，`period_scare` 和 `pregnancy_scare` 的权重就各乘 3，
直到那个周期结束。两者都和其他系数相乘。

`health` 为 `weak` 的角色（见[角色设置](#角色设置)），下面任何一件正在进行、或在同样的 48 小时内结束时，`unwell` 的权重乘 3，
不论几件都只乘一次：`smoking`、`drinking`、`smoking_weed`、`smoking_together`、`drinking_together`、`smoking_weed_together`，
或请求里带了 `fkk` 的一起做的事件，不论哪一对。被接受的 `sex_together` 不算，裸奔和天然组的动作也不算：它们不读 `fkk`。
这个系数和表里的相乘：经期里又喝过酒，就是 9 倍。它只对 `weak` 的角色成立：`health` 为 `normal` 的角色，这几件事既不加权，也不让她抽得到 `unwell`，
能让她抽到的只有表里指向 `unwell` 的那两行（见[门槛](#门槛)）。

有一种是压低而不是排除：实例从来没有过 `having_sex`、`just_have_sex` 或 `having_sex_together` 事件时，`pregnancy_scare` 权重为五分之一。没有硬性的
「只能在之后」门槛，也没有状态机：三种都从未发生的部署里，这个虚惊只是降到五分之一，不会消失。
表和常量（`FOLLOW_FACTOR`、`FOLLOW_WINDOW_HOURS`、`UNLIKELY_FACTOR`）在 `crates/eros-engine-core/src/events.rs`。

### 调用方的 `kinds`

调用方的 `kinds` 是另一个手段：角色的世界观或部署方的策略用它排除某些种类，engine 里并不丢掉这些种类。

| `kinds` | 可以抽的种类 |
|---|---|
| 不带或 `null` | 全部 91 种 |
| `[]` | 一种都不抽：响应是 `{"event": null, "message": null}` |
| `["reading", "want_quarrel"]` | 只抽列出的 |
| `{"allow": […], "disallow": […]}` | `allow` 允许的，去掉 `disallow` 列出的 |

对象里，`allow` 不带或为 `null` 表示全部允许，`[]` 表示一种都不允许；`disallow` 不带、为 `null` 或 `[]` 都不去掉任何种类；
两边都列了的种类不抽。只写 `{"disallow": […]}` 就能排除种类而不冻结其余种类，engine 以后新增的种类也会照常抽取。
对象里出现未知的键，或任何地方出现未知种类，请求都会被拒绝，所以拼错的 `disallow` 不会悄悄放出本想排除的种类；
代价是调用方要等 engine 认识某个新种类之后才能列它。写了 `snowing` 也不解除它的季节：十二月、一月、二月以外不抽（见[下雨和下雪](#下雨和下雪)）。`taking_space`、`fell_out`、`traveling_together`、`bathing_together`、`on_a_date`、`showering_together`、`sauna_together`、其余一起做的动作写入的五十八种、`formal_dinner_together`、`custom_together` 和 `taken_away` 永远不会被抽到，
所以在 `kinds` 的任何位置写它们，都按同样的方式被拒绝。

有七种带成人题材：`sudden_desire`、`strip`、`streaking`、`having_sex`、`just_have_sex`、`masturbating`，以及隐含性行为的 `pregnancy_scare`。engine 不内建这类分组；只对部分用户提供这类内容的调用方，
把它们列进 `disallow`。`having_sex_together`、`streaking_together`、`free_diving_together`、`naked_horse_riding_together`、
`naked_yoga_together`、`naked_hiking_together`、`naked_hot_spring_together`、`naked_dancing_together`、`naked_massaging_together`、`naked_catching_fish_together`、`body_washing_together` 和 `hot_tub_together` 也带成人题材，但不会被抽到：只有写入它们的那个动作被接受时才会写入，`having_sex_together`、`body_washing_together` 和 `hot_tub_together` 在用户答应她的请求时也会写入，所以这样的调用方既不发这些动作，也不发用户对这些请求的接受。`want_quarrel_superior`、`scolded_by_superior`、`hit_superior` 与 `got_hit_by_superior` 假定她有上级，在她的世界里读作老板、上司、领导、主人或君主；
没有上级的角色同样交给 `disallow` 排除。`want_quarrel_client`、`scolded_by_client`、`hit_client` 与 `got_hit_by_client` 假定她有客户，没有客户的角色也一样。

### 发起一次抽取

什么时候要由调用方决定，发不发生、发生什么由 engine 决定。没有任何东西会自己发起抽取，事件结束时也不会发出任何东西。
每次抽取带一个 `event_key`（只在本会话内有效，所以重试是安全的）、可选的 `kinds` 过滤，以及聊天回合会带的
语言、tier 和 scope 字段，因为 engine 不会在两次调用之间保存它们。响应是事件加上讲述它的那条消息，或者两者都是 `null`。
群聊或语音 session 会被拒绝，返回 `409 wrong_channel`。

### 她怎么讲出来

每种事件都由一条主动消息讲出来，除了 `away_from_phone`、`napping`、`having_sex`、两个聚会，以及亲密度档 2 以下的 `busy`、
`in_battle` 和女性角色的 `out_shopping`（见[下文](#离线类)）。这条消息走和回复同一条 companion 模型路径
（角色设定、历史窗口、记忆召回、`[now]`），不经过判官，不流式，也没有用户消息行。engine 在请求末尾补一条舞台提示，
作为最后一条 `user` 消息。提示不落库。它只陈述事实，不下指令：

```
（你刚临时接到一份工作，得马上去处理。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）
```

其余细节（什么工作、前任写了什么、哪种动物）由她根据自己的人设和世界观补全。本页各表给的是每个种类自己的那句话，下面的开头和结尾加在它前后。提示有三种变体：

- `body` 或 `trip` 种类的提示带上抽到的时长（`period` 的不带）：`（你刚出发去外地出差，要待 24 小时。）`。
- 背景期间抽到的插曲，提示以背景的状态开头：`（你正在外地出差。你刚在路上遇到了一只小动物。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）`。经期里抽到的，
  以 `你正在经期` 开头，有背景时排在背景的状态之后：`（你正在外地出差。你正在经期。你刚在路上遇到了一只小动物。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）`。
  退到后面的[中景](#中景)事件之上抽到的插曲，同样以那件事的状态开头：`（你临时接到一份工作，正在处理。你刚在路上遇到了一只小动物。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）`。
- **对方当时不在场。** 二十六种插曲的提示在种类自己那句话之后，先以 `对方当时不在场，还不知道这件事。` 收尾，其中二十三种再加上
  `你拿起手机，想跟对方说说。`，让她把发生在自己身上的事讲给用户听，而不是把用户写进事情里：
  - 两句都加：`hit_stranger`、`hit_superior`、`hit_client`、`got_hit_by_stranger`、`got_hit_by_superior`、`got_hit_by_client`、
    `scolded_by_stranger`、`scolded_by_superior`、`scolded_by_client`、`got_bumped`、`police_encounter`、`ex_wants_back`、`just_have_sex`、
    `animal_encounter`、`bird_encounter`、`got_lost`、`missed_ride`、`temp_work`、`ex_message`、`breakup`、`pregnancy_scare`、`period_scare`、
    `streaking`：`（你刚走在路上，被擦撞了一下。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）`；
  - 只加第一句：`want_quarrel_stranger`、`want_quarrel_superior`、`want_quarrel_client`：
    `（你现在对上级憋着火，很想跟上级吵一架。对方当时不在场，还不知道这件事。）`。

  这两句属于种类本身，用哪种语气讲都一样。`traveling_together` 进行中时她和用户在一起，哪个提示都不加这两句：`got_lost` 和
  `missed_ride` 各自保留两人在一起时的提示（`got_lost` 的是 `（你们一起出来玩，刚迷了路。）`），其余种类用不带这两句的提示。别的种类的提示都不加，
  `want_quarrel`（想跟对方吵架）和 `sudden_desire` 也不加。

**情绪化语气。** 部署打开 [`tones.emotional`](model-config.zh.md#tones--聊天语气仅限-chat-任务)（大于 0）时，
二十四种事件用 `emotional` 语气讲出来：十三种冲突类（`want_quarrel`、`want_quarrel_stranger`、`want_quarrel_superior`、`want_quarrel_client`、`scolded_by_stranger`、`scolded_by_superior`、`scolded_by_client`、`hit_stranger`、`hit_superior`、`hit_client`、`got_hit_by_stranger`、`got_hit_by_superior`、`got_hit_by_client`）、`got_bumped`、`police_encounter`、`ex_wants_back`、`want_to_quit_job`、`unwell`、`sick`、`period`、`sudden_desire`、`drinking`、`smoking_weed`、`just_have_sex`。这时请求只有情绪化的 system prompt 和提示：没有历史窗口、
没有记忆召回、没有 `[user_profile]`（因此没有观念），也没有亲密度结论；`[relationship_memories]` 放这段关系最近的三个 episode，`[now]`
保留正在进行的事件。这条消息的行带 `metadata.tone = "emotional"`。其余事件，以及语气关闭时的所有事件，
照上面的方式讲。`sudden_desire` 的那条消息，在[那种语气](#她想要你的时候)掷中时改用 `erotic`。

**代替突然很想要的请求。** 她的经期里或排卵日里，抽到的 `sudden_desire` 可能不讲出来，而是变成她约用户上床（见[出气](#出气)）。
这时本节其余的都不适用：提示、语气和写下的东西都照那个请求的来。

然后：

- 输出正则规则照常生效。回复为空，或被规则剥到一无所剩，什么都不写，响应的 `event` 和 `message` 都是 `null`。生成失败返回上游错误，什么都不写。
- 事件行和消息在同一个事务里写入。消息的 `sent_at` 就是事件的 `started_at`，是生成完成后取的同一个时刻；
  `ends_at` 是这个时刻加上抽到的时长。如果写入时输给了已经在进行的事件，消息随之作废。
- 这条消息是一行普通的 assistant 消息，`assistant_action_type = 'proactive'`、`metadata.proactive = 'event'`，
  在调用已读接口之前一直是未读。它不跑 post-process：不写记忆，不产生好感度事件，不动 ghost 连续次数。
  它会更新 session 的 `last_active_at`。
- **竞态时用户不优先。** 事件生成期间落进会话的用户消息不会让事件作废：不论用户有没有开口，它都已经发生。
- **可以要流式响应。** 这个路由可以改用 server-sent event 流回答：先给抽到的事件，再边生成边给她的消息。
  事件仍然和消息一起写入，所以客户端要等到这条消息的 `done` 到了才保留它。见
  [API 参考](api-reference.zh.md#openeventslife-choices-的流式响应)。

### 持续期间

某一时刻正在进行的事件，是满足 `started_at <= 该时刻 < ends_at` 的那个背景和那件插曲，再加上她的经期或月经推迟（见[她的周期](#她的周期)）。退到后面的[中景](#中景)事件在下面每一处都读作背景。在聊天里它们到达四个读取方，还有语气的抽取（见[下文](#上班时)）；
开启世界系统时，故事导演和世界导演也会读到（见[聊天之外](#聊天之外)）。
[冷却期](#一起做的动作的冷却期)只在开始它的那一回合到达下面这些读取方，之后都不提它。

- **判官**得到一行 `[近期事件]`，排在 `[需求]` 之后、`[身体状态]` 之前。先列背景，再列她的周期，最后列插曲，用 `；` 连接，
  每项形如 `{label}（{span}前开始，约 {span}后结束）`：

  ```
  [近期事件] 长途旅游（2 天前开始，约 3 天后结束）；在看书（不到 1 小时前开始，约 2 小时后结束）
  ```

  不到一小时的跨度读作 `不到 1 小时`（结束那一半此时不带 `约`）；不满 48 小时按整小时四舍五入；
  从 48 小时起按整天四舍五入。`{label}` 是每个种类固定的中文名（`reading` 是 `在看书`，`long_trip` 是
  `长途旅游`）。没有进行中的事件、没有未解释的离线时段、没有等着标记归来的存量分开、也没有未交代的虚惊（见下）时，这一行不出现。
- **回复**在 `[now]` 块里得到 `- 正在经历：`，排在时间、节日、生日和纪念日几行之后，列出同样的事件，只写结束时间；
  下文的 `- 刚才：` 行紧跟其后。两行写的都是此刻的事实，所以放在 `[now]` 里，
  不放在 `[character_state]` 里，那个块写的是这段关系目前的状况：

  ```
  - 正在经历：长途旅游（约 3 天后结束）；在看书（约 2 小时后结束）
  ```

  1:1 聊天回合里，这一轮开始的事件列在它的位置上，写作「{label}（刚开始）」。
  开始 `singing_together` 或 `disco_together` 的那一回合，那一项在括号里带上角色的 `music_taste`：
  「和对方一起蹦迪（刚开始；你的音乐品味：{music_taste}）」。
  别的项和别的读者都不带它：判官的 `[近期事件]`、合成器的 `[此刻状态]` 和场景两个任务只读标签。
  有没有 LLM 判官都一样。`/open` 开场白和事件消息带同一行。语音通话和改图的回复 prompt 不读事件；群聊发言人的回复 prompt 只为穿着那一行读它（见[群聊](group-chat.zh.md#v1-不包含)）。
  开着[场景主管](model-config.zh.md#taskspde_scene--场景主管opt-in)时，纪念日几行与 `正在经历` 之间还有一行
  `- 此刻所在：`（这一轮的场景）或 `- 刚才所在：`（这一轮之前她所在的地方）；事件的抽取两者都不读。
- **画图合成器**得到一段 `[此刻状态]`，排在 `[身体状态]` 之后，依次列背景、她的周期、插曲的标签，用 `；` 连接：

  ```
  [此刻状态]
  短途旅游；在坐火车
  ```

  聊天流水线画的每一张图都带它：聊天回合的图、事件消息自己的图，以及群聊回合的图（写发言人自己的状态）。没有进行中的事件时
  载荷里没有这一段。正在开始的事件即使还没落库也算进行中：事件消息的图画的是它讲述的事件，被接受的
  [一起做的动作](#一起淋浴泡澡和蒸桑拿)所出的图画的是它写入的事件。独立的 compose 端点和改图不发这一段。见
  [合成器](model-config.zh.md#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)。
  聊天请求带的 `user_gender` 是 `male` 或 `female`，且这一段写到的种类里有一种是她和用户一起做的（`traveling_together`、`on_a_date`
  或任何 `…_together` 种类，这一轮被接受的一起做的动作写入的那种也算），或者[告诉场景任务](#一起做的动作的冷却期)的某个种类的冷却期正在进行时，它后面再跟一段 `[对方]`，写用户的性别，图里画到用户时就按这个性别画。
  开始天然组种类、`streaking_together`、`swimming_together`、`sunbathing_together`、`scuba_diving_together`、`surfing_together`、`windsurfing_together`、`hot_spring_together` 或 `sauna_together` 的那一回合，以及 `having_sex_together` 进行期间，engine 还自己写合成器的 `[此刻穿着]`（见[她在水里穿什么](#她在水里穿什么)）；
  `having_sex_together` 进行期间，1:1 聊天的图在 `[对方]` 之后还多一段 `[亲密]`（见[激情组](#激情组)）。
  前景是 `doing_makeup` 或 `changing_clothes` 时，不论哪一对，她的 `[此刻穿着]` 都解开一半；只是 `decorum` 为 `love` 的角色化妆时照常穿着（见[化妆与换衣服](#化妆与换衣服)）。
- **调用方**从 `GET …/effects` 拿到：`event` 是进行中的插曲，`background_event` 是进行中的背景，或退到后面的[中景](#中景)事件（`temp_work`、`watching_show`、`want_to_go_out`、`want_to_go_home` 或 `breakup`），`cycle_event` 是她的经期或月经推迟。
  进行中的离线类事件和其他插曲一样作为 `event` 返回，带 `"offline": true`；客户端怎么展示由它自己决定。[冷却期](#一起做的动作的冷却期)期间 `event` 是 `null`。

文字回合按自己那行用户消息的发送时间来读事件，所以被重新驱动的回合看到的是同样的事件。

### 事件的剧本

标签只说这是什么事，不说接的是哪份工作、后来又怎么了。配置了
[`[tasks.event_script]`](model-config.zh.md#tasksevent_script--事件编剧opt-in)，并且有一组列出了这个种类时，
事件开始后由事件编剧为它写一份剧本：`premise`（底子）是这件事具体怎么回事，`beats`（拍）是接下来依次发生的事，最多八拍。
它在后台跑，没有响应等它。

**哪些事件。** 组里列出的任何插曲或背景，`having_sex_together`、`asleep_together` 和 `traveling_together` 也算。
[冷却期](#一起做的动作的冷却期)里的一起做的动作、约会、她的经期与月经推迟、对她来说离线的事件，以及剩下不超过一分钟的事件，从不写。

**什么时候写。** 等她关于这件事的话落库之后，这样剧本和她已经说出口的对得上：

| 事件由什么开始 | 编剧何时开始 |
|---|---|
| 抽到的、她讲出来的事件 | 事件和她的消息落库之后 |
| 接受了 `sex_together` 或 `fall_asleep_together` 的聊天回合 | 她的回复和事件落库之后；回复为空就没有剧本 |
| 用户答应她的请求，写入上面三种之一 | 她的回话落库之后；没有回话就没有剧本 |

**只写一次。** 剧本从不修改，所以她之后说的话不会倒灌回去。用户把对话带到别处时，后面的拍可能和已经说过的对不上。
剧本还在写时进程重启，这份剧本就丢了，那个事件没有剧本。

**她的回复**在 `正在经历` 之后，为每个有剧本的事件多一行，背景的在前：

```
- 正在经历：出差（约 14 小时后结束）；临时接到工作（约 2 小时后结束）
- 「临时接到工作」的经过：临时被叫回公司改一份明早要交的标书。已经发生的：改到一半发现数据源是错的；上司打电话来加了新要求。
```

回复读底子和已经演过的拍，以用户那条消息的时刻为准；还没演的拍不进任何回复 prompt。`正在经历` 出现在哪里，这一行就跟到哪里。
判官、画图合成器、服装管家、场景任务、群聊、语音和世界导演都不读剧本。

**下一拍**由调用方来要：`POST …/open` 带
[`occasion: "event_beat"`](api-reference.zh.md#post-v2compsessionsession_idopen)。插曲的拍排在背景的前面；退到后面的[中景](#中景)事件留着自己的剧本，它的拍按背景排。
事件对象上的 `beats_left` 是还剩几拍。事件结束时（不论提前还是到点）还没演的拍不再演。

归档这段关系会删掉她的事件的剧本，事件照常继续，只是没有剧本。

### 上班时

部署的 [`tones.focused`](model-config.zh.md#tones--聊天语气仅限-chat-任务) 大于 0 时，有些回合用 `focused` 语气回答：
像手上有工作的人那样回。在这里和下面两种语气里，冷却期都算作一件同种类的、正在进行的插曲。进行中的插曲是 `temp_work`，或者背景是 `business_trip` 而没有插曲在进行时，她就是在上班。
退到后面的 `temp_work`（见[中景](#中景)）前面有别的事，这时她不算在上班，和出差途中有插曲时一样。
这两种都绑定世界（见[她的世界](#她的世界)），也都不离线，所以只有世界里有其中一种的角色才会在上班。

| 这一轮 | 落在 `focused` 的机会 |
|---|---|
| 她在上班 | `tones.focused` 的值 |
| 不在上班，没有插曲在进行，背景不限：`employed` 为 `"full_time"`，并且 `avoidant` 为 `true`（见[角色设置](#角色设置)） | 四分之一，不管 `tones.focused` 取多少 |
| 同上，两者只有其一 | 八分之一，不管 `tones.focused` 取多少 |
| 其他 | 不掷 |

只有不带用户动作的 1:1 文字回合会掷，掷出 `emotional` 的回合仍是 `emotional`。`focused` 的回复保留聊天历史、`[user_profile]`、
记忆和关系（`[relationship]`、`[mood]`）；去掉 `[feelings]` 和 `[emotional_context]`，限定为
不超过 40 字，没有匹配的[聊天风格](model-config.zh.md#风格)时还限定为一句。不掷每轮的 nudge 骰子：`[this_turn]` 只放这一行，别的都没有：

```
- 你手上有工作，心思在工作上：回得简短利落，先顾手上的事
```

回复的行带 `metadata.tone = "focused"`。怎么掷见 [model-config.zh.md](model-config.zh.md#tones--聊天语气仅限-chat-任务)。

### 她想要你的时候

部署的 [`tones.erotic`](model-config.zh.md#tones--聊天语气仅限-chat-任务) 大于 0 时，有些消息用 `erotic` 语气写：
在 `emotional` 语气之上，加上用户是她的什么人（`[relationship]`），以及 `[this_turn]` 里一行说她想要对方的话，
这一行由这一对的 chemistry 档位决定。

| 哪条消息 | 用 `erotic` 的机会 |
|---|---|
| 她接受[激情组](#激情组)动作（`sex_together`、`body_wash_together`、`hot_tub_together`）时的那条回复 | `tones.erotic` 的值 |
| 她接受带[激情属性](#激情属性)的动作时的那条回复 | `tones.erotic` 的值 |
| 用户接受她提的 `sleep_together`（为了[出气](#出气)提的除外）、`bathe_together`、`body_wash_together` 或 `hot_tub_together` 时，她的那条回复 | `tones.erotic` 的值 |
| `sudden_desire` 开始时发的那条消息，[代替它的请求](#出气)除外 | `tones.erotic` 的值 |
| 不带用户动作的 1:1 文字回合，`sex_addict` 为 `true`（[角色设置](#角色设置)），chemistry 在档 3 及以上，没有插曲在进行，或进行中的是 `sudden_desire`、`strip`、`streaking`、`just_have_sex`、`masturbating`，或天然组、激情组的事件 | 八分之一，不管这个键取多少 |
| 其他 | 没有 |

每一行前面都有三个条件：这条消息的 `affinity_scope` 含暧昧感轴，不在冷战中，`is_virgin` 为 `true` 的角色
chemistry 在档 4 及以上。有一条不满足，消息就和没有这个键时一样。前四行里各只有那一条消息用 `erotic`；
事件持续期间之后的回合照常掷。

未经人事的角色的这条线只读卡上的 `is_virgin`，后来发生过什么都不改。上面的事件抽取把同一个键当作事实，
第一次之后就结束；语气把它当作个性：和用户上过床，不改变她是什么样的人。

`erotic` 先于 `emotional`，`emotional` 先于 `focused`。消息的行带 `metadata.tone = "erotic"`。那三行话和其余的掷法见
[model-config.zh.md](model-config.zh.md#tones--聊天语气仅限-chat-任务)。

### 她在你身边醒来的时候

部署打开 [`tones.drowsy`](model-config.zh.md#tones--聊天语气仅限-chat-任务)（大于 0）时，两人一起睡过或上过床之后，
她的第一条回复用 `drowsy` 语气来写：`emotional` 语气，加上用户是她的什么人（`[relationship]`），再加 `[this_turn]` 里一行话，
说她刚在对方身边睡醒，由这一对的 chemistry 档位决定（档位越高越撒娇）。

这一掷按键的取值，在不带用户动作的 1:1 文字回合上进行，条件是：

- 这个会话写入的最新一条 `asleep_together` 或 `having_sex_together` 事件已经结束，结束不超过 12 小时。被提前结束的事件也算；
- 事件结束之后，她在这个会话里还没写过带文字的话。那第一句话不管是什么（对动作的回复、主动消息、没掷中的那条回复），
  都会把这个时刻用掉；
- 没有插曲在进行。

没有性向条件，也没有 chemistry 门槛。`drowsy` 排在 `mean` 之后、`erotic` 之前。消息的行带 `metadata.tone = "drowsy"`。

### 冷战或心烦的时候

部署打开 [`tones.mean`](model-config.zh.md#tones--聊天语气仅限-chat-任务)（大于 0）时，下面任何一条成立，
不带用户动作的 1:1 文字回合就按键的概率用 `mean` 语气来写。最先成立的那一条决定这一回合 `[this_turn]` 里唯一的那行话：

| 原因 | `[this_turn]` 里的那一行 |
|---|---|
| 会话在[冷战](affinity-model.zh.md#冷战)中 | 三句里的一句，由这一对的 bond 档位决定（两人越亲近，她解释得越少） |
| `irritability` 为 `high`，而她对用户的耐心本来就低：`patience` 轴在 scope 里且低于 0.35，也就是让 `[mood]` 里出现不耐烦那一行的读法 | `你本来就对对方没什么耐心，现在又正烦着：话里带刺，回得冷淡简短` |
| `irritability` 为 `high`，而卡上写了 `moody: true`（见[角色设置](#角色设置)） | `你烦得很，谁来都没好脸色，对方也一样：话里带刺，回得短` |

`mean` 是冲着用户的，所以光是心烦抽不出它：没有冷战时，还要她对用户的耐心本来就低，或者她是 moody 的角色。
这条回复是默认回复带着历史，`[reply_length]` 在最低一档，`[this_turn]` 里就是那一行；它的 `[mood]` 不带 `irritability` 那一行，
那一行说的是她的火气不是冲着对方（见[状态出现在哪](#状态出现在哪)）。开启冷战的那一回合和宣布冷战的那条消息不是 `mean`；
冷战期间约会里的回合是。`mean` 排在所有语气之前。消息的行带 `metadata.tone = "mean"`。

她的回复是判官读到的内容之一，而冷战要连续三个判定回合的耐心高于最低档才结束，所以开着这个语气时冷战可能更久。

### 离线类

八个可抽取的种类会让角色联系不上，直到它们结束：`away_from_phone`、`busy`、`in_battle`、`napping`、`bros_gathering`、
`sis_gathering`、`having_sex`，以及只对女性角色生效的 `out_shopping`。离线是事件持续期间她的行为方式，
不是类别：`busy` 按时长属于 `mid`，按行为属于离线。它们的门槛、沉默、例外和事后的解释都相同；
区别只在措辞，以及她讲不讲出来。`in_battle` 的措辞让她的世界观决定它是什么：现代角色把它读成一场艰难的谈判、
一顿商务宴请或一件难办的事，历史或奇幻角色把它读成一场真正的战斗。存量的 `taking_space` 对所有角色都是离线，
走的是同一套机制（见[提出分开的存量数据](#选择存在哪)）；`taken_away` 也一样，它是被拒绝的 `bail_out` 写入的那十二个小时（见[被捕](#被捕)）。各种类及其时长见
[events 路由](api-reference.zh.md#post-v2compsessionsession_idevents)。她夜里的睡眠不是离线类种类：一条消息就把她吵醒，这一回合照常进行（见[睡眠](#睡眠)）。

**讲出来，还是沉默。** 哪些种类算离线、开始时讲不讲：

| 种类 | 谁会离线 | 讲不讲 |
|---|---|---|
| `away_from_phone`、`napping` | 所有角色 | 从不讲 |
| `busy`、`in_battle` | 所有角色 | 亲密度档 2 起讲；以下沉默 |
| `out_shopping` | 女性角色；其他角色照常回复 | 女性角色档 2 起讲、以下沉默；其他角色每一档都讲，是一件普通的插曲 |
| `bros_gathering`、`sis_gathering` | 所有角色 | 从不讲；事后由她解释 |
| `having_sex` | 性瘾角色（只对她抽取） | 从不讲；事后直说（`在做爱，对方那时发来的消息你现在才看到`），跟谁由她自己说 |
| `taking_space`（只有存量行） | 所有角色 | 从不讲 |
| `taken_away` | 所有角色 | 从不讲；她对拒绝的那条回复已经说了，事后由她解释（`被带走关了一阵，对方那时发来的消息你现在才看到`） |

亲密度档 2 及以上，`busy`、`in_battle` 和女性角色的 `out_shopping` 像其他种类一样用一条主动消息讲出来，
舞台提示只陈述事实：

```
（你接下来要忙一阵，这段时间顾不上看手机。）
（你接下来要去打一场硬仗，一段时间顾不上手机。）
（你接下来要出门逛街，这段时间顾不上看手机。）
```

档 2 以下，她一声不吭地沉默下去。讲述的那条消息为空或生成失败，
什么都不写，和任何要讲述的种类一样。

**抽到。** 她不讲的种类不调模型。事件行写入时 `message_id` 为 NULL，`started_at` 是调用的时刻，响应带着事件，
`"message": null`。`out_shopping` 算不算离线取决于角色，凡是由离线与否推出的一切都跟着这个答案走：
对不会被它带进离线的角色，它没有门槛、没有沉默，事后也没有解释。离线类种类只在角色可以沉默的地方才抽，
所以抽取要过两道借自 ghost 保护的门槛。被挡住的抽取只是把
离线类种类从允许的种类里拿掉，其他种类照常抽：

- 部署的 ghosting 开关关闭时不抽（`[tasks.pde_decision]` 上 `ghosting = false`）；
- 用户消息不足 10 条的 session 里不抽，也就是 `ghost_permitted` 守的那个下限。

门槛只作用于抽取，看的是调用方发起抽取的那个 session。一旦这一段存在，角色在所有 session 里的轮次都会沉默。
离线类种类还共享一个冷却（见[冷却与上限](#冷却与上限)）。

**持续期间。** 角色任何一个 session 里的每一轮 1:1 文字消息都会被 ghost，不经过判官，也不经过 ghost 打分。
已经讲出来的 `busy`、`in_battle` 或 `out_shopping` 同样让轮次沉默。

- 用户那一行被标记为已 ghost。它没有已读回执，因为她没有读到这条消息，角色解释之后也依然没有。
- 不调用 `record_ghost`：`ghost_streak`、`total_ghosts`、`last_ghost_at` 都不动，ghost 规则自身的否决也不受影响。
  这种沉默是处境使然，不是她对用户的判断。
- 这一轮只有三帧：`meta(ghost)`、`done`、`final`。判官没跑，所以没有 `reasoning` 帧，也没有 `body_state` 帧，
  也不存她的状态。
- `/open` 返回 `greeting: null`，不生成。检查发生在生成之前；开场白正在生成时才开始的这一段不会拦住它。

有两种轮次是例外，走正常路径：

- **动作轮次**（give、打赏、亲吻这类）。动作在语义上是线下互动，用不着手机，所以会得到回复。它的 `正在经历` 一行
  仍然列出这段离线。
- **强制出图的轮次**（`image.force = true`），永远是出图。

文字轮次也可能照样得到回复：这段关系的 [goodwill](affinity-model.zh.md#goodwill) 高于 0 时，engine 掷一次，以 `0.5 × goodwill` 的概率放行。放行的轮次按正常轮次处理；它的 `正在经历` 一行仍然列出这段离线，所以她是以正在忙的口吻回复。

ghosting 开关关闭时，已经在进行的一段不会让任何轮次沉默；轮次走正常路径，`正在经历` 一行仍然列出它。`/open` 在它持续期间仍然不返回问候。其余机制见
[ghost-mechanics.zh.md](ghost-mechanics.zh.md#engine-强制的-ghost)。

**事后。** 解释是推算出来的，不存标记。在 session `S` 里，某一时刻若满足下面三条，离线事件 `E` 就是未解释的：

- `E` 是该实例最近 90 天内已经结束的事件里最新的一次，种类是任何会把这个角色带进离线的种类；
- `S` 里有一行用户消息，在 `E` 的时间窗内被 ghost；
- `S` 里在 `E` 结束之后没有写过带文字的 assistant 消息（只有图的回复不算）。

`E` 未解释期间，在 `S` 里生成的每一条角色消息都带下面这一行：一轮回复、一条 `/open` 开场白或一条事件消息。
文字是这个种类自己的：是什么让她联系不上，以及对方那时发来的消息她现在才看到。
判官的 `[近期事件]` 行末尾会多一项 `{label}（{span}前结束，期间对方的消息你没有回）`，比如
`小睡（2 小时前结束，期间对方的消息你没有回）`。`E` 结束后写下的第一行带文字的 assistant 消息终结它，只有图的回复不算。窗内角色写过的回复
（动作轮次的那种）不算，`busy`、`in_battle` 或 `out_shopping` 开始时讲的那条消息也不算：它写在事件开始的时候，早于结束。
每个种类的文字见 [model-config.zh.md](model-config.zh.md#taskspde_decision--opt-in-llm-pde-判断器)。

```
- 刚才：小睡了一会儿，对方那时发来的消息你现在才看到
```

两个聚会从不事先讲出来，所以由这里来交代：`去了兄弟聚会，对方那时发来的消息你现在才看到` 与
`去了姐妹聚会，对方那时发来的消息你现在才看到`，判官那一行的后缀是
`兄弟聚会（{span}前结束，期间对方的消息你没有回）` 及其对应的姐妹版。女性角色的 `out_shopping` 读作
`在逛街，对方那时发来的消息你现在才看到`。存量的分开自有两种说法（见 [model-config.zh.md](model-config.zh.md#taskspde_decision--opt-in-llm-pde-判断器)）。

### 虚惊

`period_scare` 和 `pregnancy_scare` 是两个 `short` 种类，最后都证明是一场空。`pregnancy_scare` 是持续一小时的插曲，
只对不是机器的女性角色、在亲密度档 3 抽取，她的世界里有 `no_contraception` 时权重是 3 倍（见[世界规则](#世界规则)）。[她的排卵日](#她的排卵日)里有过性事之后，两者的权重都是 3 倍，直到那个周期结束。`period_scare` 是月经推迟，属于[她的周期](#她的周期)：从档 2 起，
只在她的月经该来之前的三天里抽取，持续到那一刻之后的一到三天。它进行期间不算插曲：别的插曲和背景照样会抽到。
经期里两者都不抽。她把它当作惊吓本身，用一条主动消息讲出来：

```
（按日子月经这两天就该来了，身体却一点动静都没有，你心里有点慌。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）
（你刚验了孕，验出两条杠，整个人都懵了。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）
```

**持续期间。**`正在经历` 和 `[近期事件]` 只带标签（`月经没来`、`验出怀孕`）。任何 prompt 里都没有一处说它是假的：
她还不知道。她没有离线，照常回复。

**事后。** 交代是推算出来的，不存标记。在 session `S` 里，某一时刻若满足下面两条，虚惊 `F` 就是未交代的：

- `F` 是最近 90 天内在 `S` 里讲出的 `period_scare` 或 `pregnancy_scare` 里最后结束的那一次；
- `S` 里在 `F` 结束之后没有写过带文字的 assistant 消息（只有图的回复不算）。

`F` 未交代期间，在 `S` 里生成的每一条角色消息都带下面这一行，判官的 `[近期事件]` 行末尾会多一项
`月经没来（{span}前结束，结果是虚惊一场）`（`验出怀孕` 同理）。`F` 结束后写下的第一行带文字的 assistant 消息终结它，只有图的回复不算。
她的其他 session 从不带它：她是在其中一个里讲的。月经推迟结束的那一刻就是她来月经的时候，所以读到这一行时她正在经期里。

```
- 刚才：以为月经没来，后来来了，是虚惊一场
```

同一个 session 里既有未解释的离线时段、又有未交代的虚惊时，两段文字共用这一行，离线的在前，用 `；` 连接，
判官按同样的顺序得到两项：

```
- 刚才：小睡了一会儿，对方那时发来的消息你现在才看到；以为月经没来，后来来了，是虚惊一场
```

### 她的周期

她的月经按自己的 28 天周期来。除了抽取写下的行，周期什么都不存：每当有读取方读正在进行的事件，就从实例最新的一条
`period`、最新的一条 `period_scare` 和角色的 `health` 推导出来。

**谁有月经。** 由 [`period`](#角色设置) 键决定。不写时，人类女性有，其他物种的女性没有；`true` 或 `false`
对不是机器的女性说了算；机器，以及 `gender` 不是 `"female"` 的角色，一律没有。没有月经的角色没有周期，
不论她的实例里有哪些行。

**第一次月经**和其他 `body` 种类一样抽取，但只在实例还没有 `period` 行时抽，所以只有一次（见[门槛](#门槛)），
她也像讲任何事件一样讲出来：`（你的月经来了。）`。`health` 为 `strong`、`normal`（或不写）、`weak` 时，分别持续
1、3、5 天。最新一条 `period` 行的开始时刻是周期的锚点。调用方把 `period` 排除在 `kinds` 之外，她就一直没有周期。

**之后的每一次**都在锚点之后每隔 28 天到期，时刻与锚点相同：按时间点计算，不涉及时区。它在到期时刻开始，
持续读取那一刻 `health` 给出的天数。它从不写成一行，也从不讲出来：它开始时没有任何调用到 engine，她只是正处在经期里。

**月经推迟。** `period_scare` 只在实例有锚点、亲密度档 2 及以上、下一次月经该来之前的三天里，并且既不在经期、
也没有推迟在进行时才抽：每个周期至多一次。它在 `short` 内的权重是 0.5，这三天里若有 `having_sex`、`just_have_sex`
或 `having_sex_together` 开始，就乘 3，不论几次都只乘一次；同一个周期的[排卵日](#她的排卵日)里开始过其中一种，再乘 3。它持续到到期时刻之后整整一、二或三天，机会均等。
那一次月经在推迟结束时开始，时长照常；之后的到期时刻不变。它怎么讲出来、怎么交代，见[虚惊](#虚惊)。

**三个槽位。** 某一时刻正在进行的事件至多占三个槽位：插曲、背景（出行，或经期以外的 `body` 状态）和周期
（经期或月经推迟）。周期与另外两个并行，所以她可以在旅途中来月经。`正在经历`、判官的 `[近期事件]` 和图的
`[此刻状态]` 都按背景、周期、插曲的顺序列出：

```
- 正在经历：长途旅游（约 3 天后结束）；月经中（约 2 天后结束）；在看书（约 2 小时后结束）
```

经期读作 `月经中`；进行中的月经推迟只带标签 `月经没来`。

**经期的作用**，抽到的那一次和推导出的每一次都一样：

- 不抽 `trip` 或 `body` 种类，也不抽 `period_scare` 与 `pregnancy_scare`（见[上文](#同一时间一件插曲一个背景)）；
- `unwell` 在经期里及结束后 48 小时内权重乘 3（见[关联系数](#关联系数)）；`health` 为 `normal` 的角色，这也是她抽得到 `unwell` 的时候之一（见[门槛](#门槛)）；
- 经期里抽到的插曲从经期里讲出来（见[她怎么讲出来](#她怎么讲出来)）；
- 用户戴套的 `sex_together`，以及每个在水里做的一起做的动作（`swim_together`、`scuba_dive_together`、`surf_together`、`windsurf_together`、`hot_spring_together`、`shower_together`、
  `bath_together`、`body_wash_together`、`hot_tub_together`、`free_dive_together`、`hot_spring_naked_together`），三次里有两次在判官之前就被拒，不付代价（见[一起做的动作](#一起淋浴泡澡和蒸桑拿)）；
- 用户不戴套的 `sex_together` 不会因经期被拒，那一轮 goodwill 那一掷会读 fame，并且只会接受（见[激情组](#激情组)）；
- 回合之后她不提 `sleep_together` 和 `bathe_together`（见[浪漫选择](#浪漫选择)、[一起洗澡](#一起洗澡)）；
- 抽到的 `sudden_desire` 可能变成她约用户上床（见[出气](#出气)）。

经期不涉及别的：她的需求、语气、好感度，以及她别的请求（`fall_asleep_together`、`propose`、`travel_together`、`formal_dinner`、`eat_together`）
都和平常一样。进行中的月经推迟不起上面任何作用：不排除任何种类，不带出任何种类，也不改变任何动作或请求。

**她生病的频率。** 推导出的经期不开始 `body` 类别的冷却；只有抽到的那一次会。有了锚点之后，`period`
永远退出抽取，所以每次落在 `body` 都是 `sick`、`hospitalized` 或 `post_surgery`：她生病的频率和没有月经的角色一样。

**在哪里看得到。** `GET …/effects` 把它作为 `cycle_event` 返回，与 `event`、`background_event` 并列。推导出的经期
没有 `message_id`，`changes_at` 也计入 `cycle_event` 的结束和她下一次月经的开始（见
[effects 路由](api-reference.zh.md#get-v2compsessionsession_ideffects)）。故事导演和世界导演只读事件行：
她的第一次月经和任何事件一样会被它们读到，之后的不会，`period` 行也从不是它们读到的那个在途背景（见[聊天之外](#聊天之外)）。

#### 她的排卵日

每个周期有一天：从这个周期的到期时刻起满 14 天开始的 24 小时，锚点所在的那个周期也算。它从锚点的那个钟点到第二天的同一钟点，
不对应日历上的哪一天。它和经期一样在读取时推导，从不存下，月经推迟也不会挪动它。没有周期的角色没有这一天，
还没来过第一次月经的也没有。没有 prompt 提到这一天，没有路由返回它，世界系统的导演也不读它。

这一天里：

- `sudden_desire` 在抽取里的权重乘 3，和 `sex_addict` 对它的作用相乘；
- 抽到的 `sudden_desire` 可能变成她约用户上床（见[出气](#出气)）；
- goodwill 那一掷接受用户 `sex_together` 的机会是三倍，戴不戴套都一样（见[激情组](#激情组)）；
- 她答应的、或用户答应她的性事来得粗暴。用户的 `sex_together` 被接受时，她的回复多读一句（见[激情组](#激情组)）；用户答应她的 `sleep_together` 时，
  她的回应用另一条提示：普通的请求是 （对方答应了你的邀请，你们这次想来得粗暴、激烈一点。），[不戴套的](#她不戴套的请求)和为了[出气](#出气)的见下文。图、事件和拒绝都和平常一样。

这一天之后，如果 `having_sex`、`just_have_sex` 或 `having_sex_together` 在这一天里开始过，`period_scare` 和 `pregnancy_scare` 在下一个到期时刻之前的每次抽取里
权重都各乘 3。两者什么时候才能抽到不变，戴没戴套也不读。

常量和推导在 `crates/eros-engine-core/src/cycle.rs`。

### 逛街与聚会

五个种类给她一段属于自己的时间，也给亲近的关系添一样可以想要的东西：

| 种类 | 标签 | 类别 | 权重 | 冷却 | 持续 | 门槛 |
|---|---|---|---|---|---|---|
| `saw_bag` | 看中了一个包 | `short` | 2 | 48 小时 | 1 小时 | 女性 |
| `saw_clothes` | 看中了一件衣服 | `short` | 2 | 48 小时 | 1 小时 | 女性 |
| `out_shopping` | 在逛街 | `mid` | 2 | 24 小时 | 2 到 4 小时 | 无 |
| `bros_gathering` | 兄弟聚会 | `mid` | 1 | 72 小时 | 2 到 4 小时 | 无 |
| `sis_gathering` | 姐妹聚会 | `mid` | 1 | 72 小时 | 2 到 4 小时 | 无 |

女性门槛读 `art_metadata.gender`，和 `pregnancy_scare` 的门槛一样。没有任何需求系数作用在它们身上，三个 `mid` 种类
和其他 `mid` 种类一样可以写进 `prefer_events`。`avoidant` 为 `true` 的角色，两个聚会的权重各是 3 倍（见[角色设置](#角色设置)）。五个都在住院（`hospitalized`）和术后（`post_surgery`）期间排除：她那时不在外面走动。
`saw_bag`、`saw_clothes` 和 `out_shopping` 只在有它们的世界里出现（见[她的世界](#她的世界)）。

**两个小发现。** `saw_bag` 和 `saw_clothes` 是普通的、会讲出来的插曲。亲密度档 1 时，这只是日常的一点质感，仅此而已。
从档 2 起，她可以直说自己想要；有 `tip_personality` 的角色用那份人格的口吻说，也就是打赏动作收尾时用的同一种口吻。
想要之后会不会有下文，是下游的事，engine 只负责把场景摆出来。舞台提示陈述事实，`{p}` 是角色的 `tip_personality`（去掉首尾空白）。
`saw_bag` 的提示：

| 亲密度档 | 提示 |
|---|---|
| 1 | `（你在逛街，随手看到一个挺好看的包。）` |
| 2 及以上，没有 `tip_personality` | `（你在逛街，看到一个特别喜欢的包，很想要。）` |
| 2 及以上，有 `tip_personality` | `（你在逛街，看到一个特别喜欢的包，很想要。代入你「{p}」的打赏人格，把这份心动告诉对方。）` |

`saw_clothes` 同理，把「一个」「包」换成「一件」「衣服」。

**`out_shopping`。** 只对女性角色离线；其他角色逛街时手机还在手里，照常回复。女性角色从档 2 起讲出来，
档 2 以下一声不吭地沉默（不调模型，`message_id` 为 NULL，`"message": null`）。不会被它带进离线的角色在每一档都讲它：

```
（你正在外面逛街。）
```

**两个聚会。** 两种性别都会抽到 `bros_gathering` 和 `sis_gathering`，权重相同，抽取里任何地方都没有性别系数。
这是有意为之：它读起来是平等，而撞上的那些场面本身就是内容，男性角色去了姐妹聚会，正是用户会追问的事。
两个聚会对所有角色都是离线，也从不事先讲出来：她和自己的朋友在一起，没有看手机，事后通过上文那条未解释的离线行来交代。
不想要这些的部署，像对其他种类一样把它们列进 `disallow`。

**为什么有离线事件。** 会消失的角色有自己的生活，不会围着用户转。角色正在聚会的用户，有理由去找另一个角色说话。

### 风景、演出与自拍

五种会讲出来的插曲，给她一个用户听得到的下午：`admiring_scenery`、`admiring_art`（`short`，1 小时）、`taking_selfie`
（`short`，30 分钟）、`on_the_road`（`mid`，2 到 4 小时：一段长路；只在旅行中，也只在有它的世界里（见[她的世界](#她的世界)），现代角色改抽
[交通工具](#交通工具)；`on_the_way` 仍是那 30 分钟的赶路，同样只在旅行中）与 `watching_show`（`mid`，2 到 3 小时）。期间她照常回复。提示只陈述事实，细节由她填：看的什么风景、
哪件作品、什么表演、坐的什么。请求带 `image`、部署配了 composer 时，`taking_selfie` 的消息带上这张自拍：先写她的话，
composer 照着她的话画（见 [api-reference](api-reference.zh.md#post-v2compsessionsession_idevents)）；否则只有文字。`taking_selfie`
住院也抽；其余四种要她出门。`watching_show` 是[中景](#中景)种类：没有背景在进行时，后来的事占前景，演出在后面接着看。

### 舞风

`ask_dancing`、`dance_together`、`dance_naked_together` 可以说明跳哪种舞：动作上可选的 `style`，三十六种固定舞风之一，
或 `custom` 加一个用户自己说的 `name`（1–32 字符）。舞风只进文案，不改任何规则：没有门槛、没有代价、不改语气、
不改出图规则，[`dance` 键](#她爱什么不爱什么)也不读它。

| `style` | 措辞 | `style` | 措辞 |
|---|---|---|---|
| `ballroom` | 交际舞 | `pole` | 钢管舞 |
| `courtly` | 宫廷舞 | `folk` | 民族舞 |
| `sexy` | 性感的舞 | `contemporary` | 现代舞 |
| `tiktok` | TikTok 舞 | `geisha` | 日本艺伎舞 |
| `house` | House 舞 | `disco` | 迪斯科 |
| `hiphop` | 嘻哈舞 | `street` | 街舞 |
| `flamenco` | 弗拉明戈 | `breaking` | 霹雳舞 |
| `oriental` | 东方古风舞 | `popping` | 机械舞 |
| `indian` | 印度舞 | `locking` | 锁舞 |
| `arabic` | 阿拉伯舞 | `waacking` | 甩手舞 |
| `ballet` | 芭蕾 | `voguing` | Voguing |
| `jazz` | 爵士舞 | `krump` | 狂派舞 |
| `latin` | 拉丁舞 | `shuffle` | 曳步舞 |
| `tango` | 探戈 | `hula` | 夏威夷草裙舞 |
| `cossack` | 哥萨克舞 | `turkish` | 土耳其舞 |
| `austronesian` | 南岛语族的传统舞 | `taike` | 台客舞 |
| `indigenous` | 原住民的传统舞 | `belly` | 埃及肚皮舞 |
| `african` | 非洲舞 | `custom` | 「{name}」 |
| `kpop` | 韩舞 | | |

凡是点到这个动作或它的事件的地方，舞风的措辞都顶替「舞」字：

| 位置 | 没有舞风 | 带舞风 | 自定义 |
|---|---|---|---|
| `ask_dancing` 动作 | 想看你跳支舞 | 想看你跳探戈 | 想看你跳「竹竿舞」 |
| `dance_together` 动作 | 想和你一起跳舞 | 想和你一起跳探戈 | 想和你一起跳「竹竿舞」 |
| `dance_naked_together` 动作 | 想和你一起裸舞 | 想和你一起裸着跳探戈 | 想和你一起裸着跳「竹竿舞」 |
| `dancing_together` 事件 | 和对方一起跳舞 | 和对方一起跳探戈 | 和对方一起跳「竹竿舞」 |
| `naked_dancing_together` 事件 | 和对方一起裸舞 | 和对方一起裸着跳探戈 | 和对方一起裸着跳「竹竿舞」 |

动作的措辞是判官的 `[用户动作]` 行和她回复里的动作提示读到的；事件的措辞是 `正在经历`、判官的事件行和合成器的 `[此刻状态]` 读到的，
从写入这支舞的那一回合起，直到它结束。舞蹈事件指向发出请求的那条用户消息（它的 `message_id`），和 `custom_together` 事件一样，
舞风从那条消息的动作里读：消息没了，或被改成了别的动作，事件就读作没有舞风。`ask_dancing` 不写事件，它的图从动作本身读舞风。

### 她爱什么、不爱什么

十个角色卡键说明她怎么对待某一类动作：`dance`、`naturism`、`risky`、`bet`、`underwear`、`fighting`、`camping`、`sea_activities`、`water`、`jewelry`，各为 `"love"`、`"neutral"` 或 `"dislike"`（见[角色设置](#角色设置)）。另有五个布尔键把某些动作读成其中一种取值：`loves_money`、`loves_stealing`、`loyal`、`fear_cold` 和 `fear_heat`。`outdoorsy` 和 `gaming` 也是：`outdoor` 读作 `love`，`indoor` 读作 `dislike`；`gaming` 的五个平台读作 `love`，`"none"` 读作 `dislike`。

| 键 | 它管的动作 |
|---|---|
| `dance` | `ask_dancing`、`dance_together`，带不带舞风都算 |
| `naturism` | 天然组的每个一起做的动作（见[分组](#一起做的动作的分组)），包括 `dance_naked_together`，但不包括带 `fkk` 做的别组动作，以及 `underwear`（`underwear` 键为 `neutral` 时）、`towel`、`leaves`、`leaf`、`foam` 或 `naked_apron` 的 `ask_wear`（见[请她换衣服](#请她换衣服)）。`battle_maidens` 和 `body_cult` 里为 `neutral` 或不写的键读作 `love`（见[美斗士的世界](#美斗士的世界)、[世界规则](#世界规则)）；`unclothed` 里这个键不管任何动作（见[没有衣服的世界](#没有衣服的世界)） |
| `risky` | 刺激组的每个一起做的动作，包括 `streak_together`（`fight_together` 和 `spar_together` 只在 `fighting` 为 `neutral` 时，`fight_together` 还要 `loyal` 没读作 `true`，`commit_crime_together` 只在 `loves_stealing` 没读作 `true` 时），`sea_activities` 和 `outdoorsy` 都为 `neutral` 时的 `surf_together`、`windsurf_together` 和 `scuba_dive_together`，`topless` 的 `ask_wear`，以及 `bet` 为 `neutral` 时的 `bet`。在 `crime_city` 里，`neutral` 或不写时读作 `love`（见[世界规则](#世界规则)） |
| `bet` | `bet`、`play_mahjong` 和 `play_poker`，在它为 `love` 或 `dislike` 时。它为 `neutral` 时，`bet` 归 `risky` 管，两种牌局什么都不掷：`risky` 不读它们 |
| `underwear` | `underwear` 或 `lingerie` 的 `ask_wear`，在它为 `love` 或 `dislike` 时（见[请她换衣服](#请她换衣服)） |
| `fighting` | `fight_together` 和 `spar_together`，在它为 `love` 或 `dislike` 时 |
| `camping` | `camp_together`，在它为 `love` 或 `dislike` 时；它为 `neutral` 时露营归 `outdoorsy` 管 |
| `sea_activities` | `surf_together`、`windsurf_together` 和 `scuba_dive_together`，在它为 `love` 或 `dislike` 时；它为 `neutral` 时这三个归 `outdoorsy` 管，`outdoorsy` 也为 `neutral` 才归 `risky` 管。裸体的 `free_dive_together` 归 `naturism` 管 |
| `water` | `swim_together`，在它为 `love` 或 `dislike` 时；它为 `neutral` 时游泳归 `outdoorsy` 管 |
| `outdoorsy: "outdoor"`（读作 `love`）或 `"indoor"`（读作 `dislike`） | 户外组的每个一起做的动作（见[分组](#一起做的动作的分组)），排在动作自己的键后面：`swim_together` 先读 `water`，`surf_together`、`windsurf_together` 和 `scuba_dive_together` 先读 `sea_activities`，`camp_together` 先读 `camping`，那个键为 `neutral` 才轮到它。刺激组和天然组里在户外做的动作（滑雪、裸奔、裸体徒步等）不读它 |
| `gaming`：五个平台之一（读作 `love`）或 `"none"`（读作 `dislike`） | `internet_cafe_together`；不写时什么都不掷 |
| `jewelry` | 递来的 `jewelry`、`necklace` 或 `gem`，排在 `loves_money` 前面，以及 `necklace` 或 `earrings` 的 `ask_wear_accessory`（见[请她戴上配饰](#请她戴上配饰)），在它为 `love` 或 `dislike` 时；它为 `neutral` 时，递来的东西归 `loves_money` 管，配饰什么都不掷 |
| `loves_money: true`，或在 `boom_years` 里不写（见[世界规则](#世界规则)） | `tip`，以及递来的贵重物品，也就是不留余效的物品（`car`、`jewelry`、`book` 等），读作 `love`，其中 `jewelry`、`necklace` 和 `gem` 只在 `jewelry` 为 `neutral` 时；会用掉的东西不读，用户请她吃饭、喝奶茶也不读。`ask_treat_meal` 和 `ask_treat_milk_tea`（见下） |
| `loves_stealing: true`，或在 `crime_city` 里不写（见[世界规则](#世界规则)） | `commit_crime_together`，读作 `love`，代替 `risky` |
| `loyal: true`，或在 `jianghu` 里不写（见[世界规则](#世界规则)） | `fighting` 为 `neutral` 时的 `fight_together`，读作 `love`，代替 `risky`；不管 `spar_together` |
| `fear_cold: true` | `ski_together`（见下） |
| `fear_heat: true` | `sauna_together`、`hot_spring_together`、`hot_spring_naked_together`、`sunbathe_together` 和 `hotpot_together`（见下） |

在动作归某个键管的 1:1 回合上，engine 在判官运行之前掷一次；判官之前就拒绝的规则（她的世界、她的经期、这一对的 scope、她的关系状态）
已经拒绝时不掷。`dislike` 那一侧就是[递来她不用的东西](#角色设置)的那一掷，`love` 那一侧是它的镜像：

| 键的取值 | 掷的结果 | 之后 |
|---|---|---|
| `love` | 三次里两次她答应 | 生效的回应是 `accept`，不问判官 |
| `love` | 三次里一次 | 由判官决定 |
| `dislike` | 三次里两次她拒绝 | 生效的回应是 `refuse`，不问判官，有没有 LLM 判官都一样 |
| `dislike` | 三次里一次 | 由判官决定 |
| `neutral`，或没有这个键 | 不掷 | 由判官决定 |

此后它就是一次普通的接受或拒绝：接受照常写入事件、回图；拒绝按该动作被拒的代价算（打赌和牌局被拒没有代价），
什么都不写入。被重新驱动的回合会重新掷。`smoke_weed_together` 先掷 `drug` 的习惯（见[角色设置](#角色设置)），
它没有拒绝时才掷 `risky`。她的世界也排在前面：在没有 `fighting_together` 的世界里（`atlantis` 也是），`fight_together` 不管 `fighting` 怎么写都在判官之前被拒，
而她照样会切磋，因为 `spar_together` 每个世界都适用。`no_firearms` 里递来的 `gun`、`atlantis` 里递来的 `knife` 或 `gun`，以及她的世界不让穿的款式的 `ask_wear` 也一样：
都在 `loves_money`、`naturism`、`risky` 或 `underwear` 掷骰之前被拒（见[世界规则](#世界规则)）。`dance`、`naturism`、`risky` 和 `outdoorsy` 不进任何 prompt：希望「爱跳舞」带进她说话的角色，要在人设里自己写明。`bet`、`underwear`、`fighting`、`camping`、`sea_activities`、`water`、`jewelry`、`loves_money`、`loves_stealing`、`loyal`、`fear_cold` 和 `fear_heat` 各给她的回复 prompt 加一句（见[角色卡](eros-character/eros-character-v2.0.md#the-trait-sentences)），掷的时候和其他键一样读。
`fighting` 不读打猎；怕冷、怕热都不读并肩作战、切磋和露营。

不戴套的 `sex_together` 掷的是同一掷，用的是 `risky` 和卡上的 `is_virgin` 合成的一个取值（见[激情组](#激情组)）。

没有被规则拒掉、喜好掷骰也没有定下来的动作，在判官之前还要再掷一次，掷的是这段关系的 [goodwill](affinity-model.zh.md#goodwill)（她怎么看用户这个人）与用户的 [fame](affinity-model.zh.md#fame)（他的动作在所有角色那里被接受得怎样）之和：令 `net = 0.3 × goodwill + 0.3 × fame`，高于 0 时，她以 `net` 的概率答应；低于 0 时，她以 `|net|` 的概率拒绝；其余由判官决定。`fkk` 确实让这一对脱了衣服的回合和每个 `sex_together` 只读 goodwill，不读 fame，只有她经期里不戴套的那种例外（见下）。前者高于 0 时答应的概率是 `0.6 × goodwill`，低于 0 时拒绝的概率是 `0.3 × (−goodwill)`。性向相容的一对发来的不戴套的 `sex_together`，答应的概率是 `0.6 × max(goodwill, 0)` 加上 bond 从第 3 档起的加成，不看 goodwill 的正负（见 [goodwill](affinity-model.zh.md#goodwill)）。其余的 `sex_together`，戴套的在内，高于 0 时以 `0.3 × goodwill` 答应，低于 0 时以 `0.3 × (−goodwill)` 拒绝。[她的周期](#她的周期)会改变 `sex_together` 的这一掷：经期里不戴套的，答应的概率再加 `0.3 × max(fame, 0)`，并且什么都不拒绝；[她的排卵日](#她的排卵日)里，戴不戴套都一样，答应的概率是三倍，最多为 1（见[激情组](#激情组)）。定下来的动作和喜好掷骰定下的一样不再问判官，拒绝的代价就是这个动作被拒的代价。`break_up` 和 `propose` 只由判官决定。

**怕冷和怕热。** 怕不是一种单独的取值：它挪动读这个动作的那个取值，一个动作只掷一次，不会掷两次。

| 动作 | 对应的怕为 `true` 时 |
|---|---|
| 本来就有键管的：`ski_together` 归 `risky`，`hot_spring_naked_together` 归 `naturism` | 那个取值降一级：`love` 读作 `neutral`，`neutral` 读作 `dislike`，`dislike` 不变 |
| 本来没有键管的：`sauna_together`、`hot_spring_together`、`sunbathe_together` | `dislike` |
| `hotpot_together` | 它的习惯那一掷多一条理由，和 `hotpot: false`、`diet: true` 并列（见[角色设置](#角色设置)），几条理由成立都只掷一次 |

所以这些她三次里两次在判官之前就拒绝，被拒的代价就是那个动作被拒的代价：滑雪、桑拿和温泉降 bond，其余降 chemistry（见[被拒的代价](#被拒的代价)）。又怕冷又爱冒险的角色，滑雪时和中性的角色一样，由判官决定。`fear_heat` 还让 `want_hot_spring` 和 `want_sauna` 的权重变成三分之一（见[角色设置](#角色设置)），她就很少主动想要自己随后会推掉的东西；两者仍然抽得到。

**请客。** `loves_money: true` 让她不情愿掏钱。用户的 `ask_treat_meal` 和 `ask_treat_milk_tea` 是请她请客；爱钱是这两个动作习惯那一掷多出来的一条理由，和饭的 `gluttony: false`、`diet: true`、奶茶的 `milk_tea: false` 并列（见[角色设置](#角色设置)），几条理由成立都只掷一次。所以她三次里两次在判官之前就拒绝，被拒降 chemistry，和这两个动作任何一次被拒一样。这个键不读用户自己请客的 `treat_meal` 和 `treat_milk_tea`：请客的东西是会用掉的东西。

### 请她自己脱

`ask_strip` 是 `strip` 动作的被动态：用户请她脱衣服，她自己动手。它的规则全部照 `strip`：性向不相容的一对在判官之前就被拒
（[chemistry 到第 5 档时不拒](#chemistry-到第-5-档的一对)），其余先掷 [goodwill](affinity-model.zh.md#goodwill)，掷骰没定下来的由判官决定，被拒降 chemistry，开着 `emotional` 语气时她的回复用它，
被接受且有合成器时回她的图。它不写事件，也不是 `erotic` 语气的固定时刻。在 `unclothed` 里它和 `strip` 一样
在判官之前就被拒，不付任何代价（见[没有衣服的世界](#没有衣服的世界)）。

被接受时脱到哪一步由这一对的 chemistry 档位决定，写成她这一轮的穿着，进回复也进图，盖过指定的 `outfit`：

| chemistry 档位 | 她这一轮的穿着 |
|---|---|
| 1 | 自己脱了外套（指定了 `outfit` 时：自己脱了外套，里面还穿着「{outfit}」） |
| 2 | 自己脱到只剩内衣 |
| 3 | 自己脱到只剩内裤，上身用手遮着（非女性角色：自己脱到只剩内裤） |
| 4 | 自己全脱了，用手遮着 |
| 5 | 自己全脱了，不遮不掩 |

判官读得到对这一对来说答应意味着什么：档 2 时它的那一行是
`[用户动作] 对方想让你把衣服脱了（accept：脱到只剩内衣；refuse：不脱）`。决定脱到哪一步的只有档位：不读 `is_virgin`、
bond 线和她的需求。性向不相容的一对只有在第 5 档才过得了门槛，脱到第 3 档那一步（见 [chemistry 到第 5 档的一对](#chemistry-到第-5-档的一对)）。下一轮她照计划里的穿着。

怕冷的角色在陆地上的一起做的事里光着身子时身上留着一件外套；这件事进行期间，被接受的 `ask_strip`（任何一档）或 `strip` 让她在这件事余下的时间里脱掉它（见[那件外套](#那件外套)）。

### 请她换衣服

`ask_wear` 请她换一身衣服（见[发送路由](api-reference.zh.md#post-compchatsession_idmessagestream)）。可选的 `style` 是三十九种固定款式之一，
或 `custom` 加一个用户自己说的 `name`（1 到 32 个字符）；不带款式时，换什么由她挑。它不写事件，也没有哪个款式会因她的
种族或性别被排除。有四个世界会排除款式，都在判官之前，不付任何代价：`unclothed` 带不带款式每个 `ask_wear` 都拒
（见[没有衣服的世界](#没有衣服的世界)）；`no_underwear`、`no_outerwear` 和 `leaf_clothes` 拒掉各自规矩不留的款式，后两个连 `custom` 也拒，
不带款式的请求从不拒（见[世界规则](#世界规则)）。

| `style` | 措辞 | 分组 |
|---|---|---|
| `home` | 家居服 | 一般组 |
| `casual` | 休闲服 | 一般组 |
| `sportswear` | 运动服 | 一般组 |
| `work_uniform` | 工作制服 | 一般组 |
| `underwear` | 内衣 | 天然组 |
| `lingerie` | 性感内衣 | 激情组 |
| `swimsuit` | 泳衣 | 一般组 |
| `formal` | 正装 | 一般组 |
| `gown` | 礼服 | 一般组 |
| `military` | 军服 | 一般组 |
| `favorite` | 你最喜欢的那身衣服 | 一般组 |
| `folk` | 民族服装 | 一般组 |
| `summer` | 夏装（热裤、短裤这类） | 一般组 |
| `winter` | 冬装 | 一般组 |
| `maid` | 女仆装 | 一般组 |
| `kimono` | 和服 | 一般组 |
| `qipao` | 旗袍 | 一般组 |
| `hawaiian` | 夏威夷衫 | 一般组 |
| `towel` | 浴巾 | 天然组 |
| `bathrobe` | 浴袍 | 一般组 |
| `topless` | 上空 | 刺激组 |
| `pajamas` | 睡衣 | 一般组 |
| `sexy_pajamas` | 性感睡衣 | 激情组 |
| `hanfu` | 汉服 | 一般组 |
| `court_dress` | 西式宫廷服 | 一般组 |
| `yuppie` | 雅痞装 | 一般组 |
| `gentleman` | 绅士服 | 一般组 |
| `jk_uniform` | 日式校服（JK 制服） | 一般组 |
| `jersey` | 球衣 | 一般组 |
| `yukata` | 日式浴衣 | 一般组 |
| `leaves` | 树叶做的衣服 | 天然组 |
| `leaf` | 几片树叶 | 天然组 |
| `foam` | 泡沫 | 天然组 |
| `ninja` | 忍者服 | 一般组 |
| `samurai` | 日本武士服 | 一般组 |
| `nurse` | 护士服 | 一般组 |
| `nun` | 修女服 | 一般组 |
| `monk` | 和尚服 | 一般组 |
| `naked_apron` | 裸体围裙 | 天然组 |
| `custom` | 「{name}」 | 一般组 |

不带款式的 `ask_wear` 属于一般组。这里的分组就是一起做的动作的那套分组（见[一起做的动作的分组](#一起做的动作的分组)），
凡是读动作分组的规则，读 `ask_wear` 和读一起做的动作一样：

| 分组 | 对 `ask_wear` |
|---|---|
| 一般组 | 由判官决定 |
| 天然组 | 没有性向门槛；判官之前 [`naturism` 键](#她爱什么不爱什么)会掷一次；语气开启时她的回复用 `emotional`，接受、拒绝都一样 |
| 刺激组 | 判官之前 `risky` 键会掷一次 |
| 激情组 | 性向不相容的一对和 `strip` 一样在判官之前被拒，不问判官，有没有 LLM 判官都一样（[chemistry 到第 5 档时不拒](#chemistry-到第-5-档的一对)）；此外没有任何办法越过这道门槛（`ignore_orientation` 只属于 `sex_together`）；语气开启时她的回复用 `emotional` |

**`underwear` 键。** 角色卡的 `underwear` 为 `love` 或 `dislike` 时，`underwear` 或 `lingerie` 的 `ask_wear` 在判官之前按它掷一次
（见[她爱什么、不爱什么](#她爱什么不爱什么)）：`underwear` 用它代替 `naturism`，所以这个款式只掷一次，不会掷两次；`lingerie` 先过激情组的门槛，门槛先拒。
`underwear` 为 `neutral` 或不写时，`underwear` 款式掷 `naturism`，`lingerie` 由判官决定。别的款式都不读这个键。在 `no_underwear` 里这两种请求都轮不到掷骰：世界先把它们拒掉（见[世界规则](#世界规则)）。

被拒时（包括门槛上的拒绝）降一条线，最多一档：`topless` 降 bond，和被拒的刺激组动作一样；其余款式降 chemistry，和被拒的
`ask_dancing` 一样。`topless` 没有性向门槛，也不用 `emotional` 语气。被接受的 `ask_wear`（包括 `lingerie` 和 `sexy_pajamas`）不是 `erotic` 语气的固定时刻，
`dance` 键也不读它。她的经期不对它掷骰；读事件种类的规则（chemistry 下降时结束、她压住自己的请求、故事导演）与它无关：它不写任何种类。

判官的 `[用户动作]` 行、她回复里的动作提示和合成器的用户那一行，读到的都是同一句：

| 请求 | 措辞 |
|---|---|
| 不带款式 | 想让你换身衣服 |
| 带款式 | 想让你换上{措辞}，如 想让你换上女仆装 |
| `favorite` | 想让你换上你最喜欢的那身衣服 |
| `topless` | 想让你把上身的衣服脱了 |
| `leaf` | 想让你只用几片树叶遮住身体 |
| `foam` | 想让你只用泡沫遮住身体 |
| `custom` | 想让你换上「{name}」 |

`leaf` 是身上只用几片树叶遮着、别的什么都没有，`foam` 是身上只用泡沫遮着、别的什么都没有；`leaves` 是树叶做的衣服。
判官那一行写明两种回答各自的意思：`[用户动作] 对方想让你换上女仆装（accept：换上；refuse：不换）`，`topless` 是
`（accept：上身脱光，下身不动；refuse：不脱）`，`leaf` 是 `（accept：只用几片树叶遮着；refuse：不换）`，`foam` 是 `（accept：只用泡沫遮着；refuse：不换）`。判官之前就有规则或掷骰定了结果的请求不问判官。

**图。** 被接受时，如果请求带 `image`、部署配了合成器，这一回合是出图回合，和被接受的 `ask_dancing` 一样：先是她的话，再是一条
`image_request`。不满足时只回文字，之后什么都不变。那张图里她的 `[此刻穿着]` 照这次请求写，盖过正在进行的事件（泡澡时的
什么都没穿、游泳时的泳装阶梯、性里她那一方），只管这一张图。这张图上，composer 和服装管家都看不到
换衣服之前的任何内容：`[最近场景]` 是 `（无）`，`[此刻状态]` 末尾是引擎写的那句
`刚换上对方想看的这一身，正在给对方看`
（[composer](model-config.zh.md#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)），
所以图里画的是她穿着新的这一身给对方看，不是上一轮的动作。她在哪由
[场景主管](model-config.zh.md#taskspde_scene--场景主管opt-in)决定；场景主管关闭时，这一张图的背景由
composer 自己定。她穿什么：

| 款式 | 开启服装管家 | 关闭服装管家 |
|---|---|---|
| `swimsuit` | 按她的 `gender`、这一对、她是否处女和 chemistry 档位取[泳装阶梯](#她在水里穿什么)上的那一件，但没有 什么都没穿 那一级：chemistry 到 0.95 起仍是第 5 档的泳装。不问服装管家 | 相同 |
| `swimsuit`，角色的 `gender` 既不是 `female` 也不是 `male` | 服装管家的答案 | 泳衣 |
| `towel` | 性向相容的一对是 身上只松松地裹着一条浴巾，否则是 身上只裹着一条浴巾。不问服装管家 | 相同 |
| `leaf` | 不论哪一对，都是 身上只用几片树叶遮着。不问服装管家 | 相同 |
| `foam` | 不论哪一对，都是 身上只用泡沫遮着。不问服装管家 | 相同 |
| `topless` | 服装管家的答案；它从 `[上次穿着]` 读她原来穿的 | 上身什么都没穿，下半身还是原来的：{她上一张图的穿着}；上一张图本身就是 `topless` 时，照用那张图的那一句；没有上一张图，或那张图穿着一格为空时，上身什么都没穿 |
| `favorite`，或不带款式 | 服装管家的答案 | `（无）` |
| 其余款式 | 服装管家的答案 | 款式的措辞；自定义的名字带引号，「{name}」 |

她的上一张图是这一回合之前 45 分钟内、穿着一格有内容或带着 `wear` 的那些图里她最新的一张，不管是谁定的穿着，为事件画的图也算（见[服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)）。
所以换上女仆装之后再 `topless`，下半身还是女仆装；这一句对任何性别都一样。服装管家整条链都没给出答案时，退回右边那一栏，只是 `favorite`
和不带款式时是 `（无）`。

**她在那一轮的回复。** 被接受的请求也给她回复的穿着一行定穿着，不论有没有图；那一轮不带之前的穿着。不开服装管家时，这一行是右边那一栏，
右边写 `（无）` 的就没有这一行。开启服装管家时，不问服装管家的那几行用左边那一栏，其余几行用右边那一栏，只是 `favorite`
和不带款式时没有这一行：服装管家的答案只进图。

**解开一半。** `ask_wear` 带 `fkk: true`，是请她把那一身穿成解开一半的样子（见[发送路由](api-reference.zh.md#post-compchatsession_idmessagestream)）。
它要性向相容的一对，或 [chemistry 到第 5 档的一对](#chemistry-到第-5-档的一对)；其他的一对、以及 `topless`、`leaf` 和 `foam`，这个键被忽略，请求照不带它的来。
请求的措辞带上 fkk 动作的那个后缀，按谁来读而不同：判官的那一行读到
`想让你换上女仆装（天体，衣服还穿着，只解开一半）`，她回复里的动作语境和它的历史行读到 `想让你换上女仆装（天体）`，合成器的用户行和对话记录读到不带后缀的请求。被接受时，图里她的 `[此刻穿着]` 和她回复的穿着一行读作
`{那一身}，解开了一半`，那一身照上面两张表来，表里没有时读 衣服。
它只管这一轮：这张图存下的穿着、它的 `inputs.clothing`，以及之后读她穿着的每一处，记的都只是那一身本身。
款式的分组、门槛和掷骰、被拒的代价、语气，都照不带它的请求。

**之后。** 这张图把她换上的那一身连同款式存为她的穿着，它的审计行也记下款式（`inputs.wear`，见 [LLM audit](llm-audit.zh.md#enginechat_images_events)）。
这张图之后的 45 分钟里，在更新的图存下另一身之前，这一回合自己没有穿着的回复把它当作穿着一行带上，开不开服装管家都一样
（见[带入的那一行](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)）。开启服装管家时，下一张图的服装管家在 `[上次穿着]` 里读到它，
由它判断她还穿不穿着。请求让穿着那一格空着的图（`favorite` 或不带款式，又没有别的来源给她定穿着）什么都不带，并且结束它之前的穿着。
由 engine 给她定穿着的事件的图（游泳、洗澡、性）不结束它。泳衣、浴巾、浴袍和日式浴衣还会带进水里（见[她先换了衣服](#她先换了衣服)）。

### 请她戴上配饰

`ask_wear_accessory` 请她在身上这身衣服之外戴上一样配饰（见[发送接口](api-reference.zh.md#post-compchatsession_idmessagestream)）。必填的 `accessory` 是九个之一：

| `accessory` | 她的叫法 | 戴上之后 | 请求 | 拒绝 |
|---|---|---|---|---|
| `mask` | 口罩 | 戴着口罩 | 想让你戴上口罩 | 不戴 |
| `necklace` | 项链 | 戴着项链 | 想让你戴上项链 | 不戴 |
| `earrings` | 耳环 | 戴着耳环 | 想让你戴上耳环 | 不戴 |
| `lipstick` | 口红 | 涂着口红 | 想让你涂上口红 | 不涂 |
| `shoes` | 鞋子 | 穿着鞋子 | 想让你穿上鞋子 | 不穿 |
| `socks` | 袜子 | 穿着袜子 | 想让你穿上袜子 | 不穿 |
| `stockings` | 丝袜 | 穿着丝袜 | 想让你穿上丝袜 | 不穿 |
| `hat` | 帽子 | 戴着帽子 | 想让你戴上帽子 | 不戴 |
| `tattoo_sticker` | 纹身贴纸 | 贴着纹身贴纸 | 想让你贴上纹身贴纸 | 不贴 |

它属于一般组：没有哪个世界拒绝它（`unclothed` 和三条服装规则也一样），被拒时 chemistry 降一档。只有一个角色卡键掷它：`jewelry` 为 `love` 或 `dislike` 时，掷 `necklace` 和 `earrings`
（见[她爱什么、不爱什么](#她爱什么不爱什么)）；其余配饰不读任何键。判官读到的那一行带着这样配饰自己的动词和拒绝的说法：项链是
`想让你戴上项链（accept：戴上；refuse：不戴）`，丝袜是 `想让你穿上丝袜（accept：穿上；refuse：不穿）`。它不放置事件，也不要求她有这样东西：递来的 `shoes` 和请她穿上 `shoes` 互不相干。有出图能力时被接受，这一轮出她的图。

被接受时，不论出不出图，她这一轮的穿着是一个底子加上配饰的说法，`{底子}，{戴上之后}`：`女仆装，戴着项链`。底子按顺序取第一个有值的：

1. 引擎为这一轮定的穿着，和任何一轮一样：没有衣服的世界、激情组动作、水里或裸体事件，以及怕冷的角色披着的外套；
2. 她存下的穿着，存于 45 分钟之内且不是空白，不论是谁给她穿的；
3. 服装管家的回答，在一张会问到服装管家的图上。

底子是存下的那身穿着时不问服装管家，所以这一轮她的衣服不会变。底子里已经有这句话的，保持原样；没有底子时这一轮不为配饰写穿着。
解开一半和撕破的那一行照常套在整行上。和 `ask_wear` 不同，这一轮保留 `[最近场景]` 和前景事件的 fkk 注记，合成器和服装管家的 `[此刻状态]` 末尾加上
`刚戴上对方想看的项链，正在给对方看`，用的是这样配饰自己的动词和叫法（`刚涂上对方想看的口红`、`刚穿上对方想看的丝袜`、`刚贴上对方想看的纹身贴纸`）。服装管家的 payload 没有 `[对方想让她换上]`。

**之后。** 这张图的审计行在 `inputs.clothing` 里记下这一行，在 `inputs.accessory` 里记下配饰；底子是存下的穿着时，沿用那身穿着的 `clothing_source` 和 `wear`
（见 [LLM audit](llm-audit.zh.md#enginechat_images_events)）。这张图照每张图都遵守的规则把这一行存为她的穿着，之后带着她存下穿着的地方也就带着配饰，戴着项链的泳衣仍是泳衣。
再要一样配饰就接在后面：`女仆装，戴着项链，戴着耳环`。`ask_wear` 会换掉整行。底子是引擎为性或没有衣服的世界定的穿着时，
配饰只在这一轮的图和回复里，因为那种穿着从不存下；底子是一起做的动作开始时存下的那一行时，配饰和它一起存下。不出图的一轮什么都不存。

### 脱给你看

`strip`（`short`，30 分钟，权重 1，冷却 48 小时）是她脱衣服给对方看。它要亲密度档 3，并且这一对性向相容
（见门槛表），除 `unclothed` 外每个世界都适用（见[她的世界](#她的世界)）。突然很想要会让它更容易出现，它又会让做爱更容易出现，`sex_addict` 对它的缩放与 `sudden_desire` 相同。
请求带 `image`、部署配了 composer 时，消息会像自拍一样带上她的图；提示句说她刚脱了衣服拍了一张发过去，否则说她想让对方看看。
消息里的穿着写成刚把衣服脱了，请求带 `outfit` 时写成刚把「{outfit}」脱了，所以图里不会是穿着衣服的她。它和 `sudden_desire`
一样带成人题材，只对部分用户提供这类内容的调用方把它排除。

### 一起淋浴、泡澡和蒸桑拿

用户可以请她一起淋浴、泡澡或蒸桑拿：`shower_together`、`bath_together`、`sauna_together` 三种动作，都不带自己的字段
（见[发送路由](api-reference.zh.md#post-compchatsession_idmessagestream)）。另有六十种一起做的动作，请她和用户一起做别的事（见下表）；除了 `sex_together`（见[激情组](#激情组)）和两种跳舞 `dance_together`、`dance_naked_together`（见[舞风](#舞风)），都不带自己的字段；这三种的字段全部可选。
`custom_together` 请她做用户用话说出来的事（见[用用户自己的话一起做](#用用户自己的话一起做)）。每个一起做的动作都属于一个组，engine 怎么处理它，由它所在的组和它是不是在水里做来决定（见[一起做的动作的分组](#一起做的动作的分组)）。
和任何动作一样，由判官决定。在判官之前，
性向不相容的一对发来的 `sex_together` 和 `strip` 一样被判为拒绝，除非它带 `ignore_orientation`，或这一对的 [chemistry 到了第 5 档](#chemistry-到第-5-档的一对)：不问判官，有没有 LLM 判官，她都拒绝。
这样的一对在第 5 档以下发来的 `body_wash_together` 或 `hot_tub_together` 同样如此，没有字段能越过这道门槛；
机器角色（见[角色设置](#角色设置)）收到的 `toilet_together` 同样如此，
写入的事件不属于她那个世界（见[她的世界](#她的世界)）的动作也一样：她的世界没有对应事件时收到的 `fight_together`、`cycle_together`、`disco_together`、`hot_tub_together`、`view_house_together`、`high_speed_rail_together`、`internet_cafe_together` 或 `buy_car_together`，以及没有厕所的 `no_toilets` 里的 `toilet_together`（见[世界规则](#世界规则)）；没有武器的 `atlantis` 没有 `fighting_together`。
其余一起做的动作都不因这一对的 scope 被判掉，天然组的其他动作也一样：天然组不是浪漫行为。没有 LLM 判官、或判官调用失败时，这样的动作按接受处理，性向不相容的一对发来的天然组其他动作也接受。
`smoke_together`、`smoke_weed_together`、`drink_together`、`hotpot_together`、`treat_meal`、`treat_milk_tea`、`ask_treat_meal`、`ask_treat_milk_tea`、`cook_together`、`bbq_together` 和 `seafood_together` 要过习惯掷骰（见下）。
被拒时什么都不写，按[被拒的代价](#被拒的代价)那张表降线；她的世界排除掉的动作、经期掷骰拒掉的动作（见下）、因她所乘的交通工具、或因守在前景的 `temp_work` 而被拒的动作（见[交通工具](#交通工具)、[中景](#中景)）被拒时哪条线都不降；她自己提出的 `bathe_together`（[一起洗澡](#一起洗澡)）读这些动作写下的事件：被接受的 `sex_together` 写下的 `having_sex_together` 正是让她提出的东西，那次上床之后开始的在水里的种类算洗过了，之后她就不提。它的冷却一样都不读。她的 `eat_together` 和 `formal_dinner` 的冷却同样不读这些动作；两种请求都在这些动作写下的事件或冷却期进行期间等着，`eat_together` 还要等任何一顿一起吃的饭开始满 4 小时，不论是谁提的、在角色的哪个 session 里（见[一起吃饭或吃正式大餐](#一起吃饭或吃正式大餐)）。

她的经期里（见[她的周期](#她的周期)），上面的规则没有拒掉的、戴套的 `sex_together`，以及事件在水里的一起做的动作（`swim_together`、`scuba_dive_together`、`surf_together`、`windsurf_together`、`hot_spring_together`、
`shower_together`、`bath_together`、`body_wash_together`、`hot_tub_together`、`free_dive_together`、`hot_spring_naked_together`），要在判官之前掷一次。三次里有两次她拒绝，不问判官，有没有 LLM 判官都一样：
这次拒绝什么都不写，哪条线都不降。其余那一次照平常交给判官，
判官判的拒绝照常付代价。月经推迟时不掷，不戴套的 `sex_together` 也不因经期掷（见[激情组](#激情组)）。

被接受的动作写入一个事件，与存下的回答在同一个事务里。除 `asleep_together` 是 1 到 4 小时外，每种都持续 30 分钟：

| 动作 | 事件 | 标签 | 组 | 在水里 |
|---|---|---|---|---|
| `shower_together` | `showering_together` | 和对方一起淋浴 | 天然组 | 是 |
| `bath_together` | `bathing_together` | 和对方一起洗澡 | 天然组 | 是 |
| `body_wash_together` | `body_washing_together` | 和对方一起洗泡泡浴，用身体帮彼此搓洗 | 激情组 | 是 |
| `hot_tub_together` | `hot_tub_together` | 和对方一起泡按摩浴缸 | 激情组 | 是 |
| `sauna_together` | `sauna_together` | 和对方一起蒸桑拿 | 一般组 | |
| `toilet_together` | `using_toilet_together` | 和对方一起上厕所 | 刺激组 | |
| `smoke_together` | `smoking_together` | 和对方一起抽烟 | 一般组 | |
| `fall_asleep_together` | `asleep_together` | 和对方睡在一起 | 一般组 | |
| `sex_together` | `having_sex_together` | 和对方上床 | 激情组 | |
| `walk_together` | `walking_together` | 和对方一起散步 | 户外组 | |
| `smoke_weed_together` | `smoking_weed_together` | 和对方一起抽大麻 | 刺激组 | |
| `jog_together` | `jogging_together` | 和对方一起慢跑 | 户外组 | |
| `yoga_together` | `yoga_together` | 和对方一起做瑜伽 | 户外组 | |
| `stargaze_together` | `stargazing_together` | 和对方一起看星星 | 户外组 | |
| `ride_horse_together` | `horse_riding_together` | 和对方一起骑马 | 户外组 | |
| `streak_together` | `streaking_together` | 和对方一起裸奔 | 刺激组 | |
| `drink_together` | `drinking_together` | 和对方一起喝酒 | 一般组 | |
| `hot_spring_together` | `hot_spring_together` | 和对方一起泡温泉 | 一般组 | 是 |
| `fight_together` | `fighting_together` | 和对方并肩作战 | 刺激组 | |
| `workout_together` | `working_out_together` | 和对方一起健身 | 户外组 | |
| `swim_together` | `swimming_together` | 和对方一起游泳 | 户外组 | 是 |
| `scuba_dive_together` | `scuba_diving_together` | 和对方一起水肺潜水 | 户外组 | 是 |
| `surf_together` | `surfing_together` | 和对方一起冲浪 | 户外组 | 是 |
| `windsurf_together` | `windsurfing_together` | 和对方一起玩帆板 | 户外组 | 是 |
| `cycle_together` | `cycling_together` | 和对方一起骑单车 | 户外组 | |
| `hike_together` | `hiking_together` | 和对方一起爬山 | 户外组 | |
| `ski_together` | `skiing_together` | 和对方一起滑雪 | 刺激组 | |
| `dance_together` | `dancing_together` | 和对方一起跳舞 | 一般组 | |
| `adventure_together` | `adventuring_together` | 和对方一起冒险 | 刺激组 | |
| `play_with_fire_together` | `playing_with_fire_together` | 和对方一起玩火 | 刺激组 | |
| `sing_together` | `singing_together` | 和对方一起唱歌 | 一般组 | |
| `free_dive_together` | `free_diving_together` | 和对方一起裸体自由潜水 | 天然组 | 是 |
| `commit_crime_together` | `committing_crime_together` | 和对方一起犯罪 | 刺激组 | |
| `fish_together` | `fishing_together` | 和对方一起钓鱼 | 户外组 | |
| `ride_horse_naked_together` | `naked_horse_riding_together` | 和对方一起裸体骑马 | 天然组 | |
| `yoga_naked_together` | `naked_yoga_together` | 和对方一起裸体做瑜伽 | 天然组 | |
| `hike_naked_together` | `naked_hiking_together` | 和对方一起裸体爬山 | 天然组 | |
| `hot_spring_naked_together` | `naked_hot_spring_together` | 和对方一起裸体泡温泉 | 天然组 | 是 |
| `dance_naked_together` | `naked_dancing_together` | 和对方一起裸舞 | 天然组 | |
| `massage_together` | `massaging_together` | 让对方给自己按摩 | 一般组 | |
| `massage_naked_together` | `naked_massaging_together` | 和对方脱了衣服互相按摩 | 天然组 | |
| `disco_together` | `disco_together` | 和对方一起蹦迪 | 刺激组 | |
| `rock_climb_together` | `rock_climbing_together` | 和对方一起攀岩 | 刺激组 | |
| `mushroom_together` | `eating_mushrooms_together` | 和对方一起吃迷幻蘑菇 | 刺激组 | |
| `sunbathe_together` | `sunbathing_together` | 和对方一起晒日光浴 | 户外组 | |
| `view_house_together` | `house_viewing_together` | 和对方一起看房 | 一般组 | |
| `hotpot_together` | `eating_hotpot_together` | 和对方一起吃火锅 | 一般组 | |
| `high_speed_rail_together` | `on_high_speed_rail_together` | 和对方一起坐高铁 | 一般组 | |
| `treat_meal` | `eating_together` | 和对方一起吃饭 | 一般组 | |
| `treat_milk_tea` | `drinking_milk_tea_together` | 和对方一起喝奶茶 | 一般组 | |
| `ask_treat_meal` | `eating_together` | 和对方一起吃饭 | 一般组 | |
| `ask_treat_milk_tea` | `drinking_milk_tea_together` | 和对方一起喝奶茶 | 一般组 | |
| `cook_together` | `cooking_together` | 和对方一起下厨 | 一般组 | |
| `spar_together` | `sparring_together` | 和对方切磋 | 刺激组 | |
| `buy_car_together` | `car_buying_together` | 和对方一起买车 | 一般组 | |
| `camp_together` | `camping_together` | 和对方一起露营 | 户外组 | |
| `bbq_together` | `barbecuing_together` | 和对方一起烧烤 | 户外组 | |
| `hunt_together` | `hunting_together` | 和对方一起打猎 | 刺激组 | |
| `farm_together` | `farming_together` | 和对方一起种田 | 户外组 | |
| `catch_fish_together` | `catching_fish_together` | 和对方一起捕鱼 | 户外组 | |
| `catch_fish_naked_together` | `naked_catching_fish_together` | 和对方一起裸身捕鱼 | 天然组 | |
| `seafood_together` | `eating_seafood_together` | 和对方一起吃海鲜 | 一般组 | |
| `internet_cafe_together` | `at_internet_cafe_together` | 和对方一起在网吧上网 | 一般组 | |

开始时结束正在进行的插曲和冷却期，在途的背景照常继续，和她提出的洗澡一样；让得开的[中景](#中景)事件不结束，退到后面继续。事件以用户那条消息为键，所以被重新驱动的回合只写一次。
她的约会进行期间什么都不写：约会的 `on_a_date` 保持原样，约会继续。她不把这个事件当作事件来讲，因为她对这个动作的回复已经说了；
它不离线，`asleep_together` 期间她也照常回复；这六十一种都不会被抽到。除 `fighting_together`、`cycling_together`、`disco_together`、`hot_tub_together`、`house_viewing_together`、`on_high_speed_rail_together`、`at_internet_cafe_together` 和 `car_buying_together` 外，每个世界都适用（见[她的世界](#她的世界)）。
`having_sex_together` 和 `asleep_together` 是插曲：进行期间，`正在经历`、判官和画图合成器像读其他插曲一样读它。其余种类都是[冷却期](#一起做的动作的冷却期)。
天然组和激情组的种类、`using_toilet_together` 和 `asleep_together`
不进故事导演读的事件，和她同睡请求的结果一样；其余四十六种会进。用户的一起做的动作写下的行，不论哪个种类，都指向发出请求的那条用户消息，
进去时不带讲述原文：那条消息不是她的讲述。

#### 一起做的动作的冷却期

一起做一件事，是对话正在说的事，而不是把对话锁在里面的状态。所以上面除 `having_sex_together` 和 `asleep_together` 外的每个种类，
以及 `custom_together`、`eating_together` 和 `formal_dinner_together`（不论是谁提的），都占自己的一个槽位 30 分钟，与插曲、背景并列；它是冷却期，不是正在进行的事件。

- **什么都不抽**，在它进行期间（见[同一时间一件插曲、一个背景](#同一时间一件插曲一个背景)）。
- **开始它的那一回合**，每个读取方都把这个种类读作正在进行：她回复的 `正在经历` 里它是 `（刚开始）`，合成器和服装管家的 `[此刻状态]` 里有它，
  她的穿着也按它来（见[她在水里穿什么](#她在水里穿什么)）。用户答应她的某个请求、由此写入这个种类时，她的那条回复也算这样的一回合，文字和图都是。
- **之后**，判官的 `[近期事件]`、她回复的 `正在经历`、合成器和服装管家的 `[此刻状态]` 都不再提它。两人在做什么由对话来说，对话已经走开时，她也就走开了。
- **场景任务整段 30 分钟都会被告知**，条件是这个种类属于户外组、刺激组或激情组，或者是玩水（户外组四个水上种类之外还有 `free_diving_together`）：
  [场景主管](model-config.zh.md#taskspde_scene--场景主管opt-in)和场景秘书的 `[此刻状态]` 带着它的标签，画到用户的图也保留 `[对方]` 一段。
  其余种类只告诉开始那一回合的场景秘书，一顿饭或一次洗澡的地点就是这样传到之后的回合的。
- **她穿什么**，从开始那一回合的图里存下，不论是谁给她定的穿着，之后由服装管家接手（见[这一行会存下](#这一行会存下)）。
- **提前结束**：另一个一起做的种类、会顶掉她手上事情的事件，或者对亲密的种类来说 [chemistry 下降](#亲密事件提前结束)，都会结束它。
- **照样算数的。** 她的历史里这一行和其他行一样：它改动她的状态（见[事件改动她的状态](#2-事件改动她的状态)），一顿饭算一顿饭，一次洗澡算洗过了。
  冷却期进行期间，她的请求、她的睡眠，以及 `focused`、`erotic` 和 `drowsy` 语气读它，和读一件同种类的插曲一样。
- **客户端**从 `GET …/effects` 看到 `"event": null`，`changes_at` 也不算它的结束。

`body_wash_together` 请她和用户一起洗泡泡浴，用自己的身体帮彼此搓洗；`hot_tub_together` 请她和用户一起泡按摩浴缸，也就是带水流喷头的浴缸。
两者的说法是 想和你一起洗泡泡浴，用身体帮彼此搓洗 和 想和你一起泡按摩浴缸，都不带字段。它们属于激情组，带有性的含义，而淋浴和泡澡没有：

- 性向不相容的一对和 `sex_together` 一样在判官之前被拒，除非 [chemistry 到了第 5 档](#chemistry-到第-5-档的一对)；没有字段能越过这道门槛；
- 被拒时降 chemistry，在门槛上被拒也一样（见[被拒的代价](#被拒的代价)）；
- chemistry 下降会结束它们的事件（见[亲密事件提前结束](#亲密事件提前结束)）。

其余来自激情组和水：判官之前不掷任何喜好键，语气开启时她的回复用 `emotional`，被接受时是 `erotic` 语气的一个固定时刻（见[她想要你的时候](#她想要你的时候)），经期里要掷骰，冷却期进行期间她的 `sleep_together` 请求等着；
它们也算洗过了：在一起上床之后开始的话，为那次上床她就不提一起洗澡（见[一起洗澡](#一起洗澡)）。engine 不为这两种给她定穿着，开始那一回合和之后都一样：图里画什么由动作自己的字样说，她穿的是原来那一身，或者[服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)给她穿的。
`fear_heat` 不读这两种。泡泡浴每个世界都适用；按摩浴缸只适用于能蹦迪的世界（见[她的世界](#她的世界)），
在别处她拒绝，不付代价。她自己也会提出这两种，在她的请求开始的那次洗澡期间（见[她提议更进一步](#她提议更进一步)）。

`dance_together`、`adventure_together`、`play_with_fire_together`、`sing_together` 和 `commit_crime_together`
分别请她和用户一起跳舞、冒险、玩火、唱歌、去犯罪。每种都和 `jog_together` 一样：没有性向门槛，
没有世界规则，经期里不掷骰。`play_with_fire_together` 玩的是真的火：篝火、火把、仙女棒。
`commit_crime_together` 不指明犯什么罪：这一对做什么，由用户在这一回合的文字里说，事件之后也不引出别的东西
（没有 `police_encounter`，没有别的种类）。冒险、玩火和犯罪属于刺激组，被拒时降 bond。`loves_stealing` 为 `true` 的角色，三次里有两次在判官之前就答应去犯罪，不管她的 `risky` 怎么写（见[她爱什么、不爱什么](#她爱什么不爱什么)）。

`fish_together` 请她和用户一起去钓鱼，和 `hike_together` 一样；钓没钓到鱼，engine 不做判断。`ride_horse_naked_together`、
`yoga_naked_together`、`hike_naked_together` 和 `hot_spring_naked_together` 分别是 `ride_horse_together`、`yoga_together`、`hike_together`
和 `hot_spring_together` 在天然组的对应动作；四种里只有温泉在水里，所以经期里只有它要掷骰。

游泳、滑雪和冲浪在天然组没有对应动作：决定它们的是她对这项运动的喜好。所以带 `fkk` 时，不论哪一对两人都光着，
但每一种仍由它自己的键来读（游泳是 `water` 和 `outdoorsy`，滑雪是 `risky`，冲浪是 `sea_activities`、`outdoorsy` 和 `risky`），从不读 `naturism`。

`windsurf_together` 请她和用户一起玩帆板，说法是 想和你一起玩帆板。它不带字段，和 `surf_together` 一样：户外组动作，每个世界都适用，被拒时降 bond；
它在水里，所以经期里要掷骰，她照泳装阶梯穿（见[她在水里穿什么](#她在水里穿什么)），事先换上的那一身也会留着；冷却期里她的同睡请求等着，而它是在水里的种类，算洗过了：在一起上床之后开始的话，为那次上床她就不提一起洗澡（见[一起洗澡](#一起洗澡)）。
`sea_activities` 为 `love` 或 `dislike` 时它掷 `sea_activities`，否则掷 `outdoorsy`，`outdoorsy` 也为 `neutral` 时掷 `risky`，和 `surf_together`、`scuba_dive_together` 一样（见[她爱什么、不爱什么](#她爱什么不爱什么)）。
它没有天然组的对应动作，所以 `fkk` 让两人都光着，不论哪一对。

`massage_together` 是用户给她按摩，和 `dance_together` 一样处理。`dance_naked_together` 和两人互相按摩的 `massage_naked_together`
分别是 `dance_together` 和 `massage_together` 在天然组的对应动作；两种都不在水里，经期里都不掷骰。
请她给用户按摩是 `ask_massage`，一个不写事件的动作（见[激情属性](#激情属性)）。

`disco_together`、`rock_climb_together`、`mushroom_together`、`sunbathe_together`、`view_house_together`、`hotpot_together` 和 `high_speed_rail_together`
分别请她和用户一起去蹦迪、攀岩、吃迷幻蘑菇、晒日光浴、去看房、吃火锅、坐高铁。蹦迪和吃迷幻蘑菇和 `adventure_together` 一样，攀岩和 `ski_together` 一样：
都是刺激组动作，被拒时降 bond。晒日光浴和 `swim_together` 一样属于户外组，穿着也照游泳来（见[她在水里穿什么](#她在水里穿什么)），
但它不在水里：经期里不掷骰，也不压她的同睡请求。她的洗澡请求要正在进行的是那次上床或什么都没有，所以要等它的冷却期结束（见[一起洗澡](#一起洗澡)）。看房和坐高铁是一般组动作，被拒时降 chemistry，没有喜好键管它们。
吃火锅和 `drink_together` 一样，是习惯动作（见下）。蹦迪、看房和坐高铁只适用于有它们的世界（见[她的世界](#她的世界)）。七种都没有天然组的对应动作。
`mushroom_together` 不给她任何东西：不读习惯键，也不留余效；它的事件和其他一起做的事件一样改动她的状态（见[事件改动她的状态](#2-事件改动她的状态)）。

`smoke_together`、`smoke_weed_together` 和 `drink_together` 只在三件事上算作给了她 1 份
`cigarette`、`herb` 或 `alcohol` 的 give：习惯掷骰（见[角色设置](#角色设置)）、被接受后写下的事件对她状态的改动（见[事件改动她的状态](#2-事件改动她的状态)），
以及留下的余效（见[发送路由](api-reference.zh.md#post-compchatsession_idmessagestream)）。被拒的 `smoke_together` 和 `drink_together` 降 chemistry，不降 bond，
`smoke_weed_together` 是刺激组动作，被拒时降 bond。`hotpot_together` 让她吃下 1 份 `cuisine`，在对她状态的改动和余效上算作给了它的 give，
两处都读作一道不带名字的菜（1 道菜，`{"item": "cuisine", "quantity": 1}`）；它的习惯掷骰看 `hotpot` 和 `diet`，从不看 `gluttony`，被拒时降 chemistry。
也不往[纪事](memory-layers.zh.md#纪事)里写任何时刻。

`treat_meal` 和 `treat_milk_tea` 是用户请她吃饭、喝奶茶，`ask_treat_meal` 和 `ask_treat_milk_tea` 是用户请她请客；`cook_together` 请她和用户一起下厨。
四种请客和 `drink_together` 一样，下厨和 `hotpot_together` 一样：都是一般组的习惯动作，每个世界都适用，不在水里，没有天然组的对应动作，所以 `fkk` 让两人都光着，不论哪一对。五种都不带字段。
吃饭和下厨让她吃下 1 份 `cuisine`，奶茶让她喝下 1 份 `milk_tea`，不论谁付钱；在习惯掷骰（见[角色设置](#角色设置)）、它的事件对她状态的改动（奶茶在这里算一份普通的礼物）和余效上都算作给了它的 give，
余效读作一道不带名字的菜或一杯奶茶（`{"item": "cuisine", "quantity": 1}`、`{"item": "milk_tea", "quantity": 1}`），不标明是请客。`cook_together` 的习惯掷骰看 `cooking` 和 `diet`，从不看 `gluttony`。
请她请客的两个动作把 `loves_money` 当作习惯那一掷多出来的一条理由（见[她爱什么、不爱什么](#她爱什么不爱什么)）；`fear_heat` 五种都不读。被拒时降 chemistry。
事件的标签不论谁付钱都一样；谁付钱写在动作的字样里：用户请客是想请你吃饭、想请你喝奶茶，请她请客是想让你请客吃饭、想让你请客喝奶茶，下厨是想和你一起下厨。

`spar_together`、`buy_car_together`、`camp_together`、`bbq_together` 和 `hunt_together`
分别请她和用户切磋、一起买车、露营、烧烤、打猎；字样是想和你切磋、想和你一起买车、想和你一起露营、想和你一起烧烤、想和你一起打猎。
五种都不带字段，都不在水里，所以经期里都不掷骰；都没有天然组的对应动作，所以 `fkk` 让两人都光着，不论哪一对。

- **切磋**是两人之间友好的过招；并肩作战是 `fight_together`。切磋是刺激组动作，每个世界都适用，而 `fighting_together` 只属于有它的世界。
  `fighting` 为 `love` 或 `dislike` 时掷 `fighting`，否则掷 `risky`（见[她爱什么、不爱什么](#她爱什么不爱什么)）。在 `battle_maidens` 里它和并肩作战一样会撕破她的衣服（见[美斗士的世界](#美斗士的世界)）。
- **买车**只属于有它的世界：她的世界没有 `car_buying_together` 时（每个奇幻类世界、`communist_utopia`、`drowned_world` 和 `last_train`），它和 `view_house_together` 一样在判官之前被拒，不付任何代价（见[她的世界](#她的世界)）。
  被接受时它什么都不给她：不写任何财物，不算作给了她 `car`，`loves_money` 也不读它。
- **露营**属于户外组。它掷 `camping`，`camping` 为 `neutral` 时掷 `outdoorsy`，也是被拒时降 bond 的户外动作之一（见[被拒的代价](#被拒的代价)）。
- **烧烤**和 `treat_meal` 一样是习惯动作：她吃下 1 份 `cuisine`，在习惯掷骰（`gluttony` 为 `false` 或 `diet` 为 `true`，见[角色设置](#角色设置)）和余效（`{"item": "cuisine", "quantity": 1}`）上算作给了它的 give。
  它属于户外组：习惯那一掷没有拒绝时，再掷 `outdoorsy`；它的事件按户外组事件改动她的状态，不按 give（见[事件改动她的状态](#2-事件改动她的状态)）。`fear_heat` 不读它，被拒时降 chemistry。
- **打猎**是刺激组动作，掷 `risky`。打没打到猎物，engine 不做判断；在 `battle_maidens` 里打猎不撕破任何衣服。

`farm_together`、`catch_fish_together`、`catch_fish_naked_together` 和 `seafood_together`
分别请她和用户一起种田、捕鱼、裸身捕鱼、吃海鲜；字样是想和你一起种田、想和你一起捕鱼、想和你一起裸身捕鱼、想和你一起吃海鲜。
四种都不带字段，都不绑定世界，都不在水里，所以经期里都不掷骰。

- **种田**和 `camp_together` 一样，只是没有自己的喜好键：户外组，掷 `outdoorsy`，是被拒时降 bond 的户外动作之一（见[被拒的代价](#被拒的代价)）。它没有天然组的对应动作，所以 `fkk` 让两人都光着，不论哪一对。
- **捕鱼**是用网、用笼或徒手抓鱼；用钓竿钓是 `fish_together`。它和 `hike_together` 一样：户外组，被拒时降 bond。它不是水里的动作：她不为它换泳装。它有天然组的对应动作，所以它的 `fkk` 和爬山的一样读：性向相容的一对解开一半，其余的一对忽略（见[发送路由](api-reference.zh.md#post-compchatsession_idmessagestream)）。
- **裸身捕鱼**就是那个对应动作，和 `hike_naked_together` 一样：判官之前掷 `naturism`，不因这一对的 scope 被拒，被拒时降 bond 和 chemistry，语气开启时她的回复用 `emotional`，它的事件在 chemistry 下降时结束（见[下文](#亲密事件提前结束)）。
- **吃海鲜**和 `bbq_together` 一样是习惯动作：她吃下 1 份 `cuisine`，在习惯掷骰（`gluttony` 为 `false` 或 `diet` 为 `true`，见[角色设置](#角色设置)）、它的事件对她状态的改动和余效（`{"item": "cuisine", "quantity": 1}`）上都算作给了它的 give。它留在一般组，`outdoorsy` 不读它。`fear_heat` 不读它，被拒时降 chemistry。它没有天然组的对应动作，所以 `fkk` 让两人都光着，不论哪一对。

`internet_cafe_together` 请她和用户一起去网吧上网；字样是想和你一起去网吧上网。它是一般组动作，不带自己的字段，也不在水里。
它的事件绑定世界：她的世界没有 `gaming` 时，它和 `view_house_together` 一样在判官之前被拒，不付任何代价（见[她的世界](#她的世界)）。
判官之前掷的是角色卡的 `gaming` 键（见[她爱什么、不爱什么](#她爱什么不爱什么)），被拒时降 chemistry。它没有天然组的对应动作，所以 `fkk` 让两人都光着，不论哪一对。

`sex_together` 是她自己提出的 `sleep_together` 由用户反过来提，另有自己的可选字段（见[激情组](#激情组)）。被接受后，这个会话里她的这项请求就算有了结果（见[浪漫选择](#浪漫选择)）；
用户接受她的 `sleep_together` 时也写入同一个事件。这个事件算作性：结束她的处女身份（见[角色设置](#角色设置)），也让验孕虚惊更容易出现（见[关联系数](#关联系数)）。
被接受之后用户还可以再提，每次都由判官决定。`fall_asleep_together` 同样是她自己提出的 `fall_asleep_together` 由用户反过来提：
被接受后，这个会话里她的这项请求就算有了结果，用户接受她的 `fall_asleep_together` 时也写入同一个 `asleep_together`。

被接受的一起做的动作，在请求带 `image`、部署配了 composer 时是一个出图回合，和被接受的 `photo`、`strip`、`ask_dancing` 一样：先是她的话，
再是一条 `image_request`。合成器会被告知这个事件是她此刻的状态，所以图里画的就是它；在约会里什么都不写时，这个动作的种类只作为这一回合她的状态。
起头这件事的那一回合（种类与正在进行的不同，或种类相同而词不同），合成器和服装管家不读在它之前的对话：`[最近场景]` 是 `（无）`，和被接受的 `ask_wear` 一样。接着做正在进行的那件事的动作则保留。
被拒的只回文字。部署的 [`tones.emotional`](model-config.zh.md#tones--聊天语气仅限-chat-任务) 大于 0 时，对每个天然组和激情组动作（`shower_together`、`bath_together`、
`body_wash_together`、`hot_tub_together`、`free_dive_together`、`ride_horse_naked_together`、`yoga_naked_together`、`hike_naked_together`、`hot_spring_naked_together`、`dance_naked_together`、`massage_naked_together`、`catch_fish_naked_together`、`sex_together`）的回复用 `emotional` 语气，接受、拒绝都一样；
其余一起做的动作不用。

### 一起做的动作的分组

每个一起做的动作，连同它写入的种类，都属于五个组之一：

| 组 | 动作 |
|---|---|
| 一般组 | `drink_together`、`smoke_together`、`fall_asleep_together`、`dance_together`、`sing_together`、`hot_spring_together`、`sauna_together`、`massage_together`、`view_house_together`、`hotpot_together`、`high_speed_rail_together`、`treat_meal`、`treat_milk_tea`、`ask_treat_meal`、`ask_treat_milk_tea`、`cook_together`、`buy_car_together`、`seafood_together`、`internet_cafe_together`、`custom_together` |
| 天然组 | `shower_together`、`bath_together`、`free_dive_together`、`ride_horse_naked_together`、`yoga_naked_together`、`hike_naked_together`、`hot_spring_naked_together`、`dance_naked_together`、`massage_naked_together`、`catch_fish_naked_together` |
| 刺激组 | `adventure_together`、`commit_crime_together`、`play_with_fire_together`、`fight_together`、`toilet_together`、`smoke_weed_together`、`ski_together`、`disco_together`、`rock_climb_together`、`mushroom_together`、`spar_together`、`hunt_together`、`streak_together` |
| 户外组 | `swim_together`、`scuba_dive_together`、`surf_together`、`windsurf_together`、`walk_together`、`jog_together`、`workout_together`、`yoga_together`、`cycle_together`、`hike_together`、`ride_horse_together`、`fish_together`、`catch_fish_together`、`camp_together`、`farm_together`、`stargaze_together`、`sunbathe_together`、`bbq_together` |
| 激情组 | `sex_together`、`body_wash_together`、`hot_tub_together` |

天然组是两人一起赤身做事：一般组、刺激组或户外组穿着衣服做的事光着身子做，或者本来就不穿衣服做的事，淋浴、泡澡；它不是浪漫行为。裸奔也是光着身子，但它属于刺激组：图的是大胆。激情组是性，以及带有性的含义的泡泡浴和按摩浴缸。户外组是两人一起在户外做的日常活动，四种水上活动也在其中。
代码里分组叫 `ActionGroup`，天然组是 `ActionGroup::Nude`，激情组是 `ActionGroup::Sex`，户外组是 `ActionGroup::Outdoor`。它是动作的分组：一起做的动作按它写入的种类归组，
`ask_wear` 按它的款式归组（见[请她换衣服](#请她换衣服)）。她自己被接受的请求写下的行，按它的种类归组：她的 `bathe_together` 写下的淋浴或泡澡属于天然组，她提议更进一步写下的泡泡浴或按摩浴缸、她的 `sleep_together` 写下的 `having_sex_together` 属于激情组，她的 `eat_together` 写下的 `eating_together` 和她的 `formal_dinner` 写下的 `formal_dinner_together` 属于一般组。任何响应都不带分组：客户端从上面的表里取。

**在水里。** `swimming_together`、`scuba_diving_together`、`surfing_together`、`windsurfing_together`、`hot_spring_together`、`showering_together`、`bathing_together`、`free_diving_together`、`naked_hot_spring_together`、`body_washing_together` 和 `hot_tub_together` 在水里：户外组的四个、一般组的一个、天然组的四个和激情组的两个。刺激组没有在水里的种类，桑拿也不算水。

**对应关系。** 九个种类是穿着衣服的种类的赤身版本：属于刺激组的裸奔，和八个天然组种类。

| 赤身 | 穿着衣服的种类 |
|---|---|
| `streaking_together` | `jogging_together` |
| `naked_hiking_together` | `hiking_together` |
| `free_diving_together` | `scuba_diving_together` |
| `naked_hot_spring_together` | `hot_spring_together` |
| `naked_yoga_together` | `yoga_together` |
| `naked_horse_riding_together` | `horse_riding_together` |
| `naked_dancing_together` | `dancing_together` |
| `naked_massaging_together` | `massaging_together` |
| `naked_catching_fish_together` | `catching_fish_together` |

`showering_together`、`bathing_together`、`body_washing_together` 和 `hot_tub_together` 没有对应的种类。

**分组决定什么。**

| | 一般组 | 天然组 | 刺激组 | 户外组 | 激情组 |
|---|---|---|---|---|---|
| 性向不相容的一对在判官之前被拒 | 否 | 否 | 否 | 否 | 是，除非 `sex_together` 带 `ignore_orientation`，或 [chemistry 到第 5 档](#chemistry-到第-5-档的一对) |
| 她的回复用 `emotional` 语气（语气开启时） | 否 | 是 | 否 | 否 | 是 |
| chemistry 下降时结束（[见下](#亲密事件提前结束)） | 否 | 是，`showering_together` 和 `bathing_together` 除外 | 否 | 否 | 是 |
| 进故事导演读的事件 | 是，`asleep_together` 和 `custom_together` 除外 | 否 | 是，`using_toilet_together` 除外 | 是 | 否 |
| 开始它的那一回合她的 `[此刻穿着]`（[见下](#她在水里穿什么)） | 温泉、桑拿由 engine 写，或用她事先换上的那一身；其余用服装管家的，没开服装管家时是 `（无）` | 什么都没穿；在陆地上，怕冷的角色[外面披一件外套](#那件外套) | 裸奔是 什么都没穿，[外套](#那件外套)和天然组一样；其余用服装管家的，没开服装管家时是 `（无）` | 游泳、潜水、冲浪、帆板和日光浴由 engine 写，或用她事先换上的那一身；其余用服装管家的，没开服装管家时是 `（无）` | `sex_together` 在事件进行期间一直是 什么都没穿，或按动作写；怕冷的角色[外面披一件外套](#那件外套)，带 `remain_clothing: true` 时是她本来就披着的那件；泡泡浴和按摩浴缸用服装管家的，没开服装管家时是她原来那一身 |
| 动作上的 `fkk: true`（[发送路由](api-reference.zh.md#post-compchatsession_idmessagestream)） | 解开一半或两人都不穿 | 忽略 | 两人都不穿；裸奔忽略 | 解开一半或两人都不穿 | 带 `remain_clothing: true` 的 `sex_together`：她原来穿的那一身解开一半（[见下](#激情组)）；其余忽略 |

前两行、三个喜好键和[被拒的代价](#被拒的代价)读的是动作的分组，所以对 `ask_wear` 同样成立，只是它的激情组门槛没有
`ignore_orientation`。其余几行读的是事件的种类，而 `ask_wear` 不写任何种类。在 `unclothed` 里，
她的 `[此刻穿着]` 在每个分组都是 什么都没穿，不披外套，`fkk` 也不改变她穿什么（见[没有衣服的世界](#没有衣服的世界)）。

户外组的每个动作都读 `outdoorsy`：`outdoor` 的角色容易答应，`indoor` 的角色容易拒绝。它排在动作自己的键后面：游泳先读 `water`，冲浪、帆板和潜水先读 `sea_activities`（两个都为 `neutral` 才读 `risky`），露营先读 `camping`（见[她爱什么、不爱什么](#她爱什么不爱什么)）。被拒的代价不由分组而来，各归各的：慢跑、爬山、钓鱼、骑单车、骑马、露营、种田、捕鱼和三个海上动作降 bond，游泳、散步、看星星、晒日光浴、烧烤、健身和瑜伽降 chemistry（见下）。

其余由水决定。她的经期对戴套的 `sex_together` 和每个在水里做的一起做的动作掷骰（见[上文](#一起淋浴泡澡和蒸桑拿)）。在水里的种类的冷却期或 `having_sex_together` 进行期间，
她不提 `sleep_together`（见[浪漫选择](#浪漫选择)）。她的 `bathe_together` 跟在一起上床之后：正在进行的是那个 `having_sex_together`
或什么都没有时她才提，此后开始过在水里的种类就不提（见[一起洗澡](#一起洗澡)）。它写下的淋浴或泡澡期间，她可能提议更进一步（见[她提议更进一步](#她提议更进一步)）。

#### 被拒的代价

被拒的一起做的动作或 `ask_wear` 降一条或两条线，每条都按任何被拒动作的降法来降，即一档减去 goodwill 和 bond 减掉的部分（见 [affinity-model.zh.md](affinity-model.zh.md#被拒绝的动作)）：

| 被拒的 | 降的线 |
|---|---|
| `jog_together`、`hike_together`、`ski_together`、`fish_together`、`cycle_together`、`ride_horse_together`、`camp_together`、`farm_together`、`catch_fish_together` | bond：她也许只是不喜欢户外 |
| 刺激组动作，包括 `streak_together` 和 `topless` 的 `ask_wear`，以及户外组的 `scuba_dive_together`、`surf_together` 和 `windsurf_together` | bond |
| `shower_together`、`bath_together`、`hot_spring_together`、`sauna_together` | bond：一起洗澡是日常的活动，没有性的含义 |
| `hike_naked_together`、`ride_horse_naked_together`、`catch_fish_naked_together`：上面九种户外动作里三种在天然组的对应动作 | bond 和 chemistry |
| 带了 `name` 的 `sex_together` | bond 和 chemistry |
| 其余所有，包括 `body_wash_together`、`hot_tub_together`、`hot_spring_naked_together`、`custom_together`、习惯动作 `smoke_together`、`drink_together`、`hotpot_together`、`treat_meal`、`treat_milk_tea`、`ask_treat_meal`、`ask_treat_milk_tea`、`cook_together`、`bbq_together` 和 `seafood_together`，以及其余的 `ask_wear` | chemistry |

第 1 档的线降进第 −1 档，已在最底一档的线（bond 第 −3 档、chemistry 第 −2 档）降到下限。`sex_together`、`body_wash_together` 或 `hot_tub_together` 在门槛上被拒，代价和被判官拒绝一样。她的世界、经期、她所乘的交通工具或守在前景的 `temp_work` 判的拒绝什么都不降。affinity 事件行的 `context.tier_drop` 是 `bond`、`chemistry`，两条线都降时是 `both`。

除 `tip` 和 `break_up` 之外，每一次拒绝，不管是谁拒的、降没降线，都另扣用户 `0.01` 的 [fame](affinity-model.zh.md#fame)，没有什么能减免它：goodwill 和 bond 减掉的只是线上的降幅。

### 激情组

激情组有 `sex_together`、`body_wash_together` 和 `hot_tub_together`；后两种不带字段，见[上文](#一起淋浴泡澡和蒸桑拿)。这一节讲 `sex_together`。不带字段时就是普通的请求；可选字段写明具体做什么、谁主动、双方各自还穿着什么
（见[发送路由](api-reference.zh.md#post-compchatsession_idmessagestream)）：

| 字段 | 值 |
|---|---|
| `name` | 做什么，纯文本，去掉首尾空白后 1 到 100 个字符 |
| `name_base64` | 同一内容，UTF-8 文本的 base64（STANDARD）；不能和 `name` 同时出现 |
| `active` | `"user"` 或 `"persona"`：谁主动，另一方被动 |
| `remain_clothing` | `false`（默认）：两人都全裸；`true`：她保持用户提出时的样子（见[穿着衣服做](#激情组)）；或 `{"active": …, "passive": …}`，每一方是 `"full_naked"`、`"half_naked"`、`{"custom": "…"}` 或 `{"custom_base64": "…"}`，没写的一方按 `"full_naked"`。自定义文字的长度和解码规则与 `name` 相同 |
| `ignore_orientation` | `true` 时这个请求越过性向门槛，仍由判官决定。用于调试 |
| `protection` | `true`（默认）：戴套；`false`：不戴套。不写按 `true` |

engine 不自带任何名称：客户端每次请求时传它想要的那个，engine 只把它带进提示词和图里，别处不用。像
`{"type": "sex_together", "name": "姿势甲", "active": "persona"}` 这样的例子里，`"姿势甲"` 只是占位。

- **门槛。** 性向不相容的一对发来的 `sex_together` 和 `strip` 一样在判官之前被拒，除非 `ignore_orientation` 为 `true`。[chemistry 到第 5 档时不拒](#chemistry-到第-5-档的一对)。
- **被拒时**（包括门槛上的拒绝），带了名称的降 bond 和 chemistry，没带的降 chemistry（见[被拒的代价](#被拒的代价)）。`ignore_orientation` 不改变这一点。
- **不戴套。** `protection: false` 时，请求里写明了不戴套，并且要读两个角色卡键：`risky` 和 `is_virgin` 合成一个取值，
  在判官之前掷[她爱什么、不爱什么](#她爱什么不爱什么)的那一掷。

  | `risky` | `is_virgin` | 读作 | 判官之前 |
  |---|---|---|---|
  | `love` | `false` | love | 三次里两次她答应 |
  | `love` | `true` | neutral | 不掷，由判官决定 |
  | `neutral` | `false` | neutral | 不掷，由判官决定 |
  | `neutral` | `true` | dislike | 三次里两次她拒绝 |
  | `dislike` | `false` | dislike | 三次里两次她拒绝 |
  | `dislike` | `true` | dislike | 三次里两次她拒绝 |

  既爱冒险又是处女的角色，按两样都没有来读；`dislike` 加 `is_virgin` 不会比其中一样降得更多。这一掷排在判官之前就拒绝的规则
  （上面的门槛也是其中之一）之后，所以爱冒险的角色照样会被它们拒掉。[她的经期](#她的周期)不在其中：不戴套的请求不会因经期被拒。被这一掷拒绝，代价照这个动作被拒的代价算；
  被这一掷接受，就是一次完整的被接受的 `sex_together`。每一掷剩下的那部分，以及 neutral 的几行，交给判官，判官读到的是不戴套的请求，
  并据此决定：两个键都没有的角色，不戴套和戴套得到的回答也可能不同。这里的 `is_virgin` 只读卡上的值，和 [`erotic` 语气](#她想要你的时候)
  的读法一样：第一次之后它也不失效。戴套时不读任何键；这两个键也不进任何 prompt。
  她的世界里有 `no_contraception` 时，这一条都不适用：请求按戴套收下（见[世界规则](#世界规则)）。

  性向相容的一对，[goodwill](affinity-model.zh.md#goodwill) 和 bond 会把这两头都放宽。读作 dislike 的三行，拒绝的概率从三分之二变成
  `2/3 − (0.6 × max(goodwill, 0) + bond 部分) / 2`，bond 部分在 bond 第 4 档是 `0.2`、第 5 档是 `0.3`，所以最低约 22%。
  这一掷放过去的请求，和读作 neutral 的角色的请求一样，接着掷 goodwill 那一掷，接受的概率是 `0.6 × max(goodwill, 0)` 加上
  bond 第 3、4、5 档的 `0.1`、`0.2`、`0.3`。读作 love 的角色仍是三次里两次答应。不相容的一对带 `ignore_orientation` 发来的请求两样都没有：
  掷的是表里的那一掷和普通的 goodwill 掷骰。
- **经期里不戴套。** 喜好那一掷和平常一样。之后 goodwill 那一掷还读用户的 [fame](affinity-model.zh.md#fame)，并且只会接受，概率是
  `0.6 × max(goodwill, 0)` 加上面说的 bond 部分，再加 `0.3 × max(fame, 0)`。不相容的一对带 `ignore_orientation` 发来时是
  `0.3 × max(goodwill, 0) + 0.3 × max(fame, 0)`。低于 0 的 goodwill 或 fame 不减掉什么，也不拒绝什么。这一掷没定下来的交给判官。
- **排卵日里。** 戴不戴套都一样，goodwill 那一掷接受的概率是平常的三倍，最多为 1：goodwill 为 `0.2` 的一对戴套的请求，
  一百次里接受 18 次，而不是 6 次。概率为 0 时仍是 0。低于 0 的 goodwill 照平常那样拒绝，不读 fame。
  被接受的 `sex_together`，不论是谁接受的，都来得粗暴：她回复的 `[user_action]` 在决定之后多一句，
  `对方想和你上床，你接受了。你们这次想来得粗暴、激烈一点。用你自己的话回应。`（见[她的排卵日](#她的排卵日)）。
- **谁主动。** 给了 `active` 就按它。否则看这一回合的 `user_gender` 和角色的 `art_metadata.gender`：男性用户、女性角色，用户主动；女性用户、男性角色，角色主动；其余情形用户主动。用到时才推算，从不存下。
- **文字。** 历史、判官和回复读到的动作标记是 想和你上床，带名称时是 想和你上床：「{name}」；不戴套时是 想和你上床，不戴套 或
  想和你上床，不戴套：「{name}」。戴套时不写任何字。1:1 聊天的图里 `[此刻状态]` 读作 和对方上床：「{name}」；
  `正在经历` 和判官的 `[近期事件]` 读作不带名称的 和对方上床，事件视图的 `text` 为 `null`：名称不从这些地方离开 engine。
- **存在哪。** 动作存在用户那条消息上，和 `custom_together` 的文字一样：`metadata.action` 存着纯文本的名称、`active`、`remain_clothing`、`ignore_orientation`，以及只在为 `false` 时才存的 `protection`，没有任何列或表另存一份。
  用户的 `sex_together` 写下的 `having_sex_together` 行指向那条消息（`message_id`），所以事件持续期间每张 1:1 的图都读同一个名称和穿着。
  她自己的 `sleep_together` 写下的行没有动作，按默认值读；消息没了的行也一样。不管客户端怎么发，历史路由都把名称返回为 `name_base64`、自定义穿着返回为 `custom_base64`，从不返回纯文本。
  `protection` 只以 `false` 返回：戴套的请求没有这个键。

**图。** 前景是 `having_sex_together` 的 1:1 聊天的图（包括被接受这一轮自己的图）：

- `[此刻穿着]` 写她那一方：全裸是 什么都没穿（怕冷的角色[外面披一件外套](#那件外套)），半裸是 半裸，自定义写那段文字，`remain_clothing: true` 是用户提出时她身上的那一身（见下）；
- `[对方]` 之后（没有 `[对方]` 时在 `[此刻时段]` 之后）多一段 `[亲密]`：

  ```
  [亲密]
  主动的一方：对方
  对方穿着：什么都没穿
  ```

  `主动的一方` 是 角色 或 对方（用户）；`对方穿着` 写用户那一方，读法和 `[此刻穿着]` 读她那一方相同。不带字段的 `sex_together` 也有这一段，两人全裸，主动的一方按默认规则。

**穿着衣服做。** `remain_clothing: true` 让她保持用户提出时的样子，同一个动作上的 `fkk: true` 把那一身解开一半：

| 她原来穿的 | 她的 `[此刻穿着]` | 带 `fkk: true` |
|---|---|---|
| 什么都没穿 | 什么都没穿 | 什么都没穿 |
| [外套那一行](#那件外套) | 外套那一行 | 外套那一行 |
| 一行穿着 | 那一行 | `{那一行}，解开了一半` |
| 已经解开一半的一行，或 半裸 | 那一行 | 那一行 |
| 不知道 | 穿着衣服 | `衣服，解开了一半` |

`[亲密]` 里用户那一方，她光着身子时也读 什么都没穿，外套那一行也算，否则读 穿着衣服，带 `fkk` 时读 `衣服，解开了一半`。
不带 `remain_clothing: true` 时，`fkk` 对 `sex_together` 没有任何作用。

她原来穿的，从用户提出的那条消息发出时正在进行的事件里读：

| 那条消息发出时正在进行的 | 她原来穿的 |
|---|---|
| 按默认值的 `having_sex_together`，或读不到动作的 | 什么都没穿 |
| 分别给了双方穿着的 `having_sex_together` | 她那一方 |
| 本身就带 `remain_clothing: true` 的 `having_sex_together` | 那一次图里她的样子，最多往回读三次这样的动作 |
| 请求带了 `fkk` 的 `asleep_together` | 什么都没穿 |
| 其他（冷却期也算），或什么都没有 | 她存下的穿着，前提是那条消息发出时它还在 45 分钟的窗口内 |

所以游泳或裸体徒步之后，她原来穿的就是那个动作开始时存下的那一行（见[这一行会存下](#这一行会存下)），或者之后服装管家、用户给她换上的那一身。
那条消息发出时正在进行的是让她解开一半的 `doing_makeup` 或 `changing_clothes`（见[化妆与换衣服](#化妆与换衣服)）时，她的那一行也照图里的样子解开一半。
怕冷的角色，图里披着外套的地方，她原来穿的就是外套那一行：她存下的穿着是它的时候，或者在让她光着身子的 `having_sex_together` 之后，
除非那以后有被接受的 `ask_strip` 或 `strip` 把外套脱掉；
本身就保持穿着的那次动作之后也一样，直到那次动作期间有被接受的 `ask_strip` 或 `strip`（见[那件外套](#那件外套)）。
不另存任何东西：被接受的那一轮读它手上已有的事件，这件事的事件持续期间之后的每一轮，都重新读那条消息发出时正在进行的事件，所以这一行在整个事件里不变。
她存下的穿着用的是这一轮读到的那一份，所以她在事件中途换上的衣服，会出现在之后的回合里。
和任何一次一样，图的 `inputs.clothing` 记的是图里她的那一行，`clothing_source` 为 `engine`，她存下的穿着不写，也不问服装管家。

内置的合成器提示词会读这一段：她的穿着按 `[此刻穿着]`，用户的按 `[亲密]`，盖过 `[此刻状态]` 字面上的意思，构图跟着谁主动走
（见[合成器](model-config.zh.md#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)）。
群聊的图和事件消息的图手上没有动作，也没有 `user_gender`：那里 `having_sex_together` 读作 什么都没穿（怕冷的角色读外套那一行）和不带名称的标签，没有 `[亲密]`。
`protection` 不给图加任何东西：`[此刻穿着]` 和 `[亲密]` 与戴套时相同，事件的标签仍是 和对方上床，合成器和服装管家只在引用用户那一行的地方读到这几个字。

### 激情属性

一起做的动作属于某个组；不是一起做的动作的那些动作，可以带激情属性。带它的有五种：`french_kiss`、`tease`、`lick`、`touch`，
以及 `ask_massage`，即用户请她给用户按摩（标记是 想让你帮忙按摩）。这五种都不带字段，不写事件，也不是出图回合。
`strip`、`kiss` 和 `hug_from_behind` 不带这个属性；`strip` 有自己的门槛，规则相同，[`ask_strip`](#请她自己脱) 用的是同一道门槛。

- **门槛。** 性向不相容的一对发来的这类动作，和 `sex_together` 一样在判官之前被拒，不问判官，有没有 LLM 判官都一样。
  [chemistry 到第 5 档时不拒](#chemistry-到第-5-档的一对)；此外没有任何办法越过这道门槛：`ignore_orientation` 只属于 `sex_together`。被拒时降 chemistry，和被判官拒绝一样。
- **她的回复。** 被接受时，她的回复是 `erotic` 语气的一个固定时刻（见[她想要你的时候](#她想要你的时候)）。被拒，或没掷中、某个条件不满足时，
  回复和没有 `tones.erotic` 时一样：部署的 [`tones.emotional`](model-config.zh.md#tones--聊天语气仅限-chat-任务) 大于 0 时，`french_kiss`、`tease` 和 `touch` 用 `emotional`，接受、拒绝都一样；
  `lick` 和 `ask_massage` 没有自己的语气。

### 用用户自己的话一起做

`custom_together` 带一个 `text`，1 到 100 个字符，校验和 `custom` 相同
（见[发送路由](api-reference.zh.md#post-compchatsession_idmessagestream)）。它请她和用户一起做这件事。判官之前没有任何规则把它判掉：
没有性向门槛，没有世界规则，经期里也不掷骰。被拒时降 chemistry，她的回复不用 `emotional` 语气。用户的话进判官时带引号，
写成 `[用户动作] 对方想和你一起做一件事：「{text}」`；在 user 角色的历史标记 `（想和你一起：{text}）` 里不带引号，和 `custom` 一样。

被接受时写入 `custom_together`（30 分钟，每个世界都适用，从不讲出来，不离线），写入方式和每个一起做的动作的事件一样：
与存下回答的写入在同一个事务里，结束正在进行的插曲和冷却期，约会里什么都不写。它是一般组的种类，所以是[冷却期](#一起做的动作的冷却期)，不告诉场景任务。被接受的这一回合是出图回合，和其他一样。这一行的 `message_id`
是发出请求的那条用户消息，而她讲出来的事件的 `message_id` 是她自己的消息；用户的话就在那条消息里：engine 从那一行的
`metadata.action.text` 读出，别处不存。事件的标签印在哪里（被接受的这一回合的 `正在经历` 和 `[此刻状态]`，约会里也一样），哪里就读作 和对方一起：「{text}」。事件视图以 `text` 带出它。那条消息没了，`text` 为 `null`，标签读作 和对方一起做一件事。
这个种类不进故事导演读的事件：它装的是什么不得而知，它的 `message_id` 也不是她的讲述。它既不是 chemistry 下降会结束的种类，也不让她压住自己的请求。

### chemistry 到第 5 档的一对

chemistry 对每一对都计分，不看 scope，所以性向不相容的一对也能到第 5 档（0.90 及以上）。到了这一档，凡是用户发起的事，都把这一对当作
chemistry 第 3 档的性向相容的一对来读：

| 规则 | 对这一对 |
|---|---|
| `sex_together`、`body_wash_together`、`hot_tub_together`、`strip`、`ask_strip`、激情属性的动作、`lingerie` 或 `sexy_pajamas` 的 `ask_wear` 在判官之前的门槛 | 不拒：由判官按这一对自己的 affinity 决定 |
| 被接受的 `ask_strip` 脱到哪一步 | 第 3 档那一步 |
| 她的泳装（[见下](#她在水里穿什么)），`swimsuit` 的 `ask_wear` 也算 | 性向相容的第 3 档那一行，处女那一栏照用 |
| 桑拿的阶梯 | 第 3 档那一句，身上只松松地裹着一条浴巾 |
| 浴巾：`towel` 的 `ask_wear`、泡温泉时的退路 | 身上只松松地裹着一条浴巾 |
| 有赤身[对应种类](#一起做的动作的分组)的种类上的 `fkk`，和 `ask_wear` 上的 `fkk` | 解开一半 |

不到第 5 档，这一对照原样读。分数取这一回合或这张图手上的那个（衰减之后、本轮 delta 之前），每次都重新读：进行中的事件每一轮按当时读到的这一对来措辞和穿着，
历史行按读它的那一回合来措辞。

她自己发起的事只读 scope，不看 chemistry：她的 `strip` 和 `streaking` 事件（见[门槛](#门槛)）、她的浪漫选择、她约上床和约洗澡的请求、她提议更进一步、`erotic` 语气，
还有提示词里这段关系的称呼。所以在第 5 档过了门槛的动作，被她接受时不是 `erotic` 语气的固定时刻。

### 她在水里穿什么

开始下面这些种类的那一回合，以及 `having_sex_together` 或请求带了 `fkk` 的 `asleep_together` 进行期间，engine 自己写合成器的 `[此刻穿着]`，盖过群聊导演的 `clothing` 和指定的 `outfit`：

| 种类 | `[此刻穿着]` |
|---|---|
| 天然组的种类、`streaking_together` | 什么都没穿 |
| `having_sex_together` | 什么都没穿；1:1 聊天的图写她那一方的穿着（见[激情组](#激情组)） |
| `swimming_together`、`sunbathing_together`、`scuba_diving_together`、`surfing_together`、`windsurfing_together`、`hot_spring_together` | 她的泳装（见下） |
| `hot_spring_together`，角色的 `gender` 既不是 `female` 也不是 `male` | 一条浴巾：性向相容的一对是 身上只松松地裹着一条浴巾，否则是 身上只裹着一条浴巾 |
| `sauna_together` | 桑拿的阶梯（见下） |
| 被用户的 `fkk` 脱到两人都不穿的种类（见[发送路由](api-reference.zh.md#post-compchatsession_idmessagestream)） | 什么都没穿，盖过上面每一行 |
| 有赤身[对应种类](#一起做的动作的分组)、被用户的 `fkk` 解开一半的种类 | 不带 `fkk` 时它读的那一行，没有时读 衣服，后面接 ，解开了一半；已经是 什么都没穿 的那一行保持原样 |
| 她自己的 `doing_makeup` 或 `changing_clothes`，不论哪一对；`decorum` 为 `love` 时化妆除外（见[化妆与换衣服](#化妆与换衣服)） | 没有这件事时她会穿的那一行，没有时读 衣服，后面接 ，解开了一半；什么都没穿、半裸和已经解开一半的那一行保持原样 |

在陆地上（晒日光浴除外）这一行是 什么都没穿 时，`fear_cold` 为 `true` 的角色外面披着一件外套（见[那件外套](#那件外套)）。
在 `unclothed` 里这些行都不写：她在每张图里都是 什么都没穿，不披外套，也没有带进水里的那一身（见[没有衣服的世界](#没有衣服的世界)）。

**她的泳装**看 `art_metadata.gender`、这一对是否性向相容、她是否处女和 chemistry 档位。性向相容的一对里的女性角色：

| chemistry | 不是处女 | 处女 |
|---|---|---|
| 第 1 档（0.15 以下） | `Tankini top` 或 `Bralette bikini`，机会均等 | `navy one-piece swimsuit with name patch and a front drain flap` |
| 第 2 档（0.15 到 0.35） | `Triangle bikini` | `navy one-piece swimsuit with name patch and a front drain flap` |
| 第 3 档（0.35 到 0.62） | `Bandeau bikini` | `navy one-piece swimsuit with name patch and a front drain flap` |
| 第 4 档（0.62 到 0.90） | `Halter bikini` | `Halter bikini` |
| 第 5 档，0.95 以下 | `String bikini` | `String bikini` |
| 0.95 及以上 | 什么都没穿 | 什么都没穿 |

性向相容的一对里的男性角色：

| chemistry | `[此刻穿着]` |
|---|---|
| 第 1 档 | `rash guard with board shorts` |
| 第 2 档 | `board shorts` |
| 第 3 档 | `swim trunks` |
| 第 4 档 | `square-cut swim trunks` |
| 第 5 档，0.95 以下 | `swim briefs` |
| 0.95 及以上 | 什么都没穿 |

性向不相容的一对：女性角色是 `plain one-piece swimsuit`，男性角色是 `board shorts`，第 5 档以下不看 chemistry；到第 5 档，穿性向相容的第 3 档那一行（见 [chemistry 到第 5 档的一对](#chemistry-到第-5-档的一对)）。其他 `gender` 或没写：游泳时什么都不写，合成器读[服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)的穿着，没开服装管家时是 `（无）`；
泡温泉时裹一条浴巾，性向相容的一对裹得松松的。

**桑拿的阶梯**看这一对是否性向相容和 chemistry 档位，不分 `gender`：

| chemistry | 性向相容 | 性向不相容 |
|---|---|---|
| 第 1 档 | 身上只穿着一件浴袍 | 身上只穿着一件浴袍 |
| 第 2 档 | 身上只裹着一条浴巾 | 身上只穿着一件浴袍 |
| 第 3、4 档 | 身上只松松地裹着一条浴巾 | 身上只裹着一条浴巾 |
| 第 5 档 | 什么都没穿 | 身上只松松地裹着一条浴巾 |

- **第 1 档挑哪一件**按动作定：从发出请求的那条用户消息取，所以她的回复和这一轮的图写的是同一件。
  被接受的 `swimsuit` 的 `ask_wear` 在它自己那一轮挑一次。
- **档位**按 chemistry 分数算，切法和每个 chemistry 标签一样；0.95 是第 5 档里的一条线。分数取图的那条路径合成时手上的那个：聊天回合是衰减之后、
  本轮 delta 之前的 affinity，群聊是发言人那个座位的，事件消息是衰减之后的 affinity。
- **处女**指卡上写了 `is_virgin`，而且从来没有过 `having_sex`、`just_have_sex` 或 `having_sex_together` 行（见[角色设置](#角色设置)）：和用户的第一次就结束了它。
  只在答案能改变这一行时才去读（女性角色、性向相容、写了 `is_virgin`、第 3 档及以下）；读失败时记一条日志，按卡上的值。
- **衣物名称**照上表的英文原样写进这一格。
- **性向相容**的判法和 `strip` 一样：scope 里有暧昧感轴。图读它自己请求的 scope：这一轮的 `affinity_scope`、群聊发言人的 `member_scopes`、
  事件请求的 `affinity_scope`。请求没带 scope 时按不相容读。不相容的一对到 chemistry 第 5 档时，照第 3 档的相容一对来穿
  （见 [chemistry 到第 5 档的一对](#chemistry-到第-5-档的一对)）。
- **哪些回合。** 被接受的那一回合（它的种类算正在进行，约会里被接受的那一回合也算，那里这个种类只是这一回合她的状态），
  以及用户答应她的某个请求、由此写入这个种类时她的那条回复；`having_sex_together` 和请求带了 `fkk` 的 `asleep_together` 是进行期间的每一回合、每一张图。
- **合成器的这一格和她的回复。** 1:1 聊天回合里，这一行也是她回复的穿着一行，不论画不画图。她的衣柜不动，合成器的审计行在 `inputs.clothing` 里记下发出去的穿着。
  别的种类不适用，被用户的 `fkk` 脱了的、和她的 `doing_makeup` 或 `changing_clothes` 除外：泡泡浴、按摩浴缸、其余一起做的种类，以及她自己的 `showering`、`bathing`，仍然是「状态为准」。

#### 这一行会存下

开始一起做的动作的那一回合，图里她穿着什么就存为她的穿着，不论是谁给她定的：engine 写的那一行、她带进水里的那一身、服装管家的回答。
存的是图里的样子，所以 `fkk` 的解开一半、[那件外套](#那件外套)和被撕破的衣服都在里面。那一回合之后，engine 不再为这个种类给她定穿着，`fkk`、外套和撕破也不再套一遍：

- **开启[服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)时**，下一张图会问它，它在 `[上次穿着]` 里读到存下的这一行。它可以让她保持原样，也可以在对话已经走开时给她换上别的，它的回答照样存下。
- **没开时**，没有别的来源给她定穿着的图，在同样的 45 分钟里沿用 engine 存下的那一行，所以裸体自由潜水之后的下一张图不会又给她穿上衣服。这样的图不延长那 45 分钟。
- **她的回复**在同样的 45 分钟里把 engine 存下的那一行当作穿着一行带上，开不开服装管家都一样。
- **用户要的优先。** 冷却期里被接受的 `ask_wear` 或 `ask_strip` 给它那张图定穿着，之后的图读的也是它。用户要她换上的泳衣、浴巾、浴袍或日式浴衣，
  服装管家让它保持原样之后仍然算数，所以可以带进下一次水里（见[下文](#她先换了衣服)）。

开始那一回合没有图就什么都不存，和没有图的被接受的 `ask_wear` 一样。
`having_sex_together` 和 `asleep_together` 什么都不存：它们是正在进行的事件，她在那之前的穿着保持不变。

#### 她先换了衣服

她刚为被接受的 [`ask_wear`](#请她换衣服) 换过衣服时，天然组和激情组之外在水里的一起做的动作，以及晒日光浴和蒸桑拿，会留着她换上的那一身，代替上面 engine 写的那一句：

| 她换上的（`inputs.wear`） | `swimming_together`、`sunbathing_together`、`scuba_diving_together`、`surfing_together`、`windsurfing_together` | `hot_spring_together`、`sauna_together` |
|---|---|---|
| `swimsuit` | 留着 | 留着 |
| `towel` | 留着 | 留着 |
| `bathrobe`、`yukata` | 照上面那一句 | 留着 |
| 其余款式，包括 `topless` | 照上面那一句 | 照上面那一句 |

- **读取。** 开始这件事的那一回合，读发出请求的那条用户消息之前 45 分钟内她最新的那张图。这就是被接受的 `topless` 那一行背后的那次读取（见[她的上一张图](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)），只是在那条消息的时刻做。
  那张图的 `inputs.wear` 是表里这个种类会留着的款式、穿着那一格又不为空时，`[此刻穿着]` 就是那张图的穿着，原样照用，开不开服装管家都一样。
  否则照上面的方式穿。换衣服和一起做的动作之间又拍了一张图时，那张图才是那条消息之前最新的一张，没有可留的 `wear` 时照上面的方式穿。
  `topless` 不会留着：先换泳衣、再 `topless`、再去游泳，游泳时照泳装阶梯穿。
- **审计行。** 留着那一身的图，审计行记下发出去的穿着、`clothing_source` 为 `engine`，以及同一个 `wear`。这张图也把它存为她的穿着，
  所以之后的回复会带上它；在它之后 45 分钟内开始的第二个在水里的事件也会接着留着它，从这一行读到。
- **没有消息就不留。** 没有用户消息提出的事件，或那条消息已经没了的，照上面的方式穿。读取失败时记一条警告，按没有图处理。

#### 那件外套

`art_metadata.fear_cold` 为 `true` 的角色，engine 让她在陆地上光着身子时，她肩上留着一件外套。engine 本来写 什么都没穿 的地方，改写成：

```
身上只披着一件外套，里面什么都没穿
```

- **什么时候。** 以下几条都成立：`fear_cold` 为 `true`，不管 `fear_heat` 怎么写；她的世界不是 `unclothed`（见[没有衣服的世界](#没有衣服的世界)）；engine 写 什么都没穿 是因为这一回合开始了一件一起做的事（天然组的种类、裸奔，或被用户的 `fkk` 脱到两人都不穿的种类），
  或者因为正在进行的 `having_sex_together` 或 `asleep_together` 让她光着身子；这件事不在水里（见[一起做的动作的分组](#一起做的动作的分组)），
  也不是 `sunbathing_together` 或 `sauna_together`；这件事开始以来，还没有被接受的 `ask_strip` 或 `strip` 让她脱掉外套（见下）。所以裸奔、裸体徒步、骑马、
  做瑜伽、跳舞或按摩，裸身捕鱼，性，以及被 `fkk` 脱到两人都不穿的陆地上的动作，都会带上它；游泳、潜水、冲浪、帆板、温泉、桑拿、淋浴、泡澡、泡泡浴、按摩浴缸和晒日光浴从来不带。
- **不碰的。** 其余每一行：`sex_together` 里半裸或自定义的那一方、`fkk` 给性向相容的一对的那句解开一半、泳装和桑拿的阶梯、
  `ask_wear` 的那一行、天然事件之外 `ask_strip` 或 `strip` 写的那一行，以及她自己的 `strip` 事件。她自己的 `showering`、`bathing` 和 `streaking`
  没有 engine 写的那一行，也就不带外套。
- **脱掉它。** 被接受的 `ask_strip`（任何一档都算）或 `strip`，让她脱掉外套，做这个动作的那一轮就算：
  从那一轮起，这一行（engine 写的，或存为她穿着的那一行）又是 什么都没穿。engine 从这件事开始以来，或存下外套的那一回合以来，存下的被接受的动作里读出这一点，她与用户的任何一个会话里的都算；
  不为它另存任何东西，也不重置任何东西。被拒绝的，或在这件事开始之前被接受的，外套照样留着；下一件光着身子的事开始时，外套又在身上，
  带 `remain_clothing: true` 的 `sex_together` 除外（见下）。
- **穿着衣服做。** 带 `remain_clothing: true` 的 `sex_together` 不另外给她披外套：它保持用户提出时她身上的样子（见[激情组](#激情组)）。
  那时她披着外套，这一行就是外套那一行：它是她存下的穿着，或者那条消息发出时正在进行的上床让她披着它光着身子，而且从那以后没有被接受的
  `ask_strip` 或 `strip` 把外套脱掉。这次动作的事件进行期间被接受的 `ask_strip` 或 `strip`，做这个动作的那一轮就算，会把带过来的外套脱掉。
  只有 1:1 聊天的图读 `remain_clothing`：群聊的图和事件消息的图里，`having_sex_together` 从这次动作开始就披上外套，和陆地上任何光着身子的事一样。
- **仍然算光着。** 外套只改字，不改状态。凡是判断她是不是光着身子的地方，都把外套那一行当成光着：`fkk` 像对待 什么都没穿 一样不动它，
  她那一方是外套那一行时，`[亲密]` 里用户那一方读作 什么都没穿。
- **出现在哪。** 就在 engine 那一行出现的地方：1:1 回合她回复里的穿着一行、图的 `[此刻穿着]`（群聊发言人的图和事件消息的图都算），
  以及图的审计行，它的 `inputs.clothing` 记下外套那一行，`clothing_source` 为 `engine`（见 [LLM 审计](llm-audit.zh.md#enginechat_images_events)）。
  开始一起做的动作的那一回合把它连同她的穿着存下（见[这一行会存下](#这一行会存下)）；上床和同睡不存。
- **事件仍然说她光着。** 只改穿着这一行。事件的标签（和对方一起裸体爬山）、`fkk` 的后缀 `（天体，两人都不穿衣服）` 和讲述这件事的其余每一行，
  对回复、判官、服装管家和合成器都照没有外套时那样写。回复可能两样都读到；外套那一行本身就说了外套里面什么都没穿。
  内置的合成器提示词把外套画成敞开、披在她肩上，下面的身体光着，盖过说她光着的 `[此刻状态]`
  （见[合成器](model-config.zh.md#taskschat_image_prompt_compose--出图-prompt-合成器图片轮次必需)）。
- **她的上一张图。** 披着外套的图和其他图一样是她的上一张图：紧接着来的 `topless` 的 `ask_wear` 会把外套那一行读成她刚才穿的
  （见[请她换衣服](#请她换衣服)）。

### 亲密事件提前结束

除淋浴和泡澡外的天然组种类和激情组的种类（`free_diving_together`、`naked_horse_riding_together`、
`naked_yoga_together`、`naked_hiking_together`、`naked_hot_spring_together`、`naked_dancing_together`、`naked_massaging_together`、`naked_catching_fish_together`、`body_washing_together`、`hot_tub_together` 和 `having_sex_together`），在用户于事件开始之后做的某件事
让这一对的 chemistry 档位下降时结束。规则看种类，不看是谁提的：她自己被接受的 `sleep_together` 请求写下的行也这样结束。`showering_together` 和 `bathing_together` 没有性的含义，不论是谁提的都不这样结束。

- **算数的。** 聊天回合的 affinity 写入，条件是这一回合的用户消息在事件开始之后发出：被拒的动作降档是最常见的情形；不降档的被拒动作（如被拒的 `tip`），它自己的结论让 chemistry 跨过档位边界时也算；chemistry 的[窗口](affinity-model.zh.md#窗口)收口、让这条线跨过档位边界的回合同样算：
  收口之前伤人的话当轮就反映在 `warmth` 和 `patience` 上，要等收口让档位下降，事件才结束。
  用户拒绝了她的请求时的降档，条件是回答在事件开始之后。被接受的分手，不论是她提的还是用户提的，条件是 chemistry 落进第 −1 档让档位下降了（见[分手的代价](affinity-model.zh.md#分手的代价)）。
- **不算的。** 只由时间衰减造成的档位下降；让这个事件开出来的那一回合，以及写入来得晚的更早的回合；约会里的回合和约会的结算；只在 bond 线上的下降；
  chemistry 在第 1 档与第 −1 档之间的挪动，这两档同一个标签（继续掉进第 −2 档就算）；她的世界、经期、她所乘的交通工具或守在前景的 `temp_work` 判的拒绝本身，它不降档（但它的结论仍可能让这条线下降，见上）。淋浴、泡澡，以及一般组、刺激组和户外组的事件，如温泉、裸奔、游泳，不这样结束。
- **效果。** 这几种里正在进行的事件或冷却期就此结束：`ends_at` 变成这次写入的时刻。背景和周期行继续。不会讲出来，也不写消息；
  从下一个回合起，她的状态块和她的图不再带这个事件。结束的写入单独进行，在 affinity 写入提交之后，所以两者之间崩溃的话，事件会一直跑到存下的结束时间。

按这样的事件的 `ends_at` 排过任何东西的客户端，每个回合之后重读事件（[`GET …/effects`](api-reference.zh.md#get-v2compsessionsession_ideffects)）。

### 日常里的小事

八种会讲出来的插曲，填进她的一天。它们都是 `short`，都不让她离线，也都不带图，除 `want_to_quit_job` 和 `streaking` 外每个世界都适用（见[下文](#她的世界)）；她的世界里有 `undersea` 时不抽 `want_to_see_sea`（见[世界规则](#世界规则)）：

| 种类 | 标签 | 类别 | 权重 | 冷却 | 持续 | 门槛 | 提示 |
|---|---|---|---|---|---|---|---|
| `bird_encounter` | 遇到一只鸟 | `short` | 2 | 12 小时 | 30 分钟 | 无 | `（你刚看到一只鸟停在不远处。）` |
| `ex_wants_back` | 前任来求复合 | `short` | 0.5 | 30 天 | 1 小时 | 亲密度档 2，且卡上 `is_virgin` 不为 `true` | `（你的前任刚来找你，说想复合。）` |
| `want_to_quit_job` | 想辞职 | `short` | 1 | 7 天 | 1 小时 | `employed` 不为 `"free"` | `（你刚冒出想辞职的念头。）` |
| `pondering_life` | 在思考人生 | `short` | 2 | 48 小时 | 1 小时 | 无 | `（你刚一个人发呆，在想人生的事。）` |
| `streaking` | 刚裸奔了一圈 | `short` | 0.5 | 30 天 | 30 分钟 | 亲密度档 3，且性向相容 | `（你刚一时兴起，脱光了跑了一圈。）` |
| `want_to_see_sea` | 想去看海 | `short` | 2 | 72 小时 | 1 小时 | 她的世界不是 `undersea`（见[世界规则](#世界规则)） | `（你现在很想去看海。）` |
| `want_hot_spring` | 想去泡温泉 | `short` | 1 | 72 小时 | 1 小时 | 无 | `（你现在很想去泡温泉。）` |
| `want_sauna` | 想去洗桑拿 | `short` | 1 | 72 小时 | 1 小时 | 无 | `（你现在很想去洗桑拿。）` |

提示只陈述事实，细节由她填：什么鸟、前任说了什么、工作的事她打算怎么办。`high` 的 `outing` 让 `want_to_see_sea` 权重翻倍（见[下文](#1-需求给种类加权)），`sea_activities` 为 `love` 时它是 3 倍、`dislike` 时三分之一（见[角色设置](#角色设置)）；
`hygienic` 把 `want_hot_spring` 和 `want_sauna` 和洗澡、泡澡一起缩放，`fear_heat` 让这两种权重为三分之一（见[角色设置](#角色设置)）。一件事会牵出另一件：前任发来消息或刚分手，前任更可能来求复合；
被上级或客户骂了、或临时接到工作，她更可能想辞职；分手、想吵架或想辞职，会让她想起人生；想人生又会让她想去看海（见[关联系数](#关联系数)）。
住院和术后期间，她不会遇到鸟，也不会裸奔；那几种「想去」和两种心事照样会来。

`streaking` 和 `strip` 一样带成人题材：`sex_addict` 对它的缩放与 `sudden_desire` 相同，只对部分用户提供这类内容的调用方把它排除。

### 冲突的对象

十三种讲出来的插曲写明对方是谁：用户（只有 `want_quarrel`）、路人、上级或客户。想吵架还没有发生：她正憋着。被骂、打人和被打已经发生。它们都没有门槛，不会让她离线，也不带图，每个世界都适用（见[下文](#她的世界)）。每一种都用 `emotional` 语气讲（见[她怎么讲出来](#她怎么讲出来)），`got_bumped` 也一样。

| 种类 | 标签 | 类别 | 权重 | 冷却 | 持续 | 场所 | 提示 |
|---|---|---|---|---|---|---|---|
| `want_quarrel` | 想跟对方吵架 | `short` | 0.25 | 48 小时 | 1 小时 | 中性 | `（你现在心里憋着火，很想跟对方吵一架。）` |
| `want_quarrel_stranger` | 想跟路人吵架 | `short` | 0.25 | 48 小时 | 1 小时 | 户外 | `（你刚在外面被一个路人惹到了，很想跟那人吵一架。）` |
| `want_quarrel_superior` | 想跟上级吵架 | `short` | 0.25 | 48 小时 | 1 小时 | 室内 | `（你现在对上级憋着火，很想跟上级吵一架。）` |
| `want_quarrel_client` | 想跟客户吵架 | `short` | 0.25 | 48 小时 | 1 小时 | 室内 | `（你现在对一个客户憋着火，很想跟那个客户吵一架。）` |
| `scolded_by_stranger` | 被路人骂了 | `short` | ⅓ | 72 小时 | 1 小时 | 户外 | `（你刚在外面被一个路人骂了一顿。）` |
| `scolded_by_superior` | 被上级骂了 | `short` | ⅓ | 72 小时 | 1 小时 | 室内 | `（你刚被上级骂了一顿。）` |
| `scolded_by_client` | 被客户骂了 | `short` | ⅓ | 72 小时 | 1 小时 | 室内 | `（你刚被一个客户骂了一顿。）` |
| `hit_stranger` | 打了路人 | `short` | ⅙ | 14 天 | 1 小时 | 户外 | `（你刚动手打了一个路人。）` |
| `hit_superior` | 打了上级 | `short` | ⅙ | 14 天 | 1 小时 | 室内 | `（你刚动手打了上级。）` |
| `hit_client` | 打了客户 | `short` | ⅙ | 14 天 | 1 小时 | 室内 | `（你刚动手打了一个客户。）` |
| `got_hit_by_stranger` | 被路人打了 | `mid` | ⅙ | 14 天 | 4 小时 | 户外 | `（你刚被一个路人打了。）` |
| `got_hit_by_superior` | 被上级打了 | `mid` | ⅙ | 14 天 | 4 小时 | 室内 | `（你刚被上级打了。）` |
| `got_hit_by_client` | 被客户打了 | `mid` | ⅙ | 14 天 | 4 小时 | 室内 | `（你刚被一个客户打了。）` |

提示只陈述事实，细节由她填：说了什么、她为什么生气、这一下为了什么。跟用户吵架没有亲密度门槛，自己也不改好感度、不连到冷战：她的消息开了这个头，用户的回复和任何一轮一样交给判官。

想吵架让 `pondering_life` 更可能出现，被上级或客户骂了让 `want_to_quit_job` 更可能出现；被打让 `unwell` 更可能出现，`health` 为 `normal` 的角色也因此才抽得到它（见[关联系数](#关联系数)）。住院和术后期间，`want_quarrel_stranger`、`scolded_by_stranger` 和打人、被打的六种不抽（见[上文](#同一时间一件插曲一个背景)）。

三个角色键给它们加权（见[角色设置](#角色设置)）：`employed` 管点名上级或客户的八种，`outdoorsy` 按场所管户外和室内的那些（见[户外还是室内](#户外还是室内)），`moody` 管全部十三种。一个家族的各个种类分摊它的权重，合计为：想吵架和被骂各 1，打人和被打各 ½。`employed` 和 `outdoorsy` 只碰到一个家族里的一部分对象，所以设了它们的角色，这个家族的权重会比这个数多或少。`outdoorsy` 取中性、`moody` 不写时：

| 家族 | `free` | `part_time` | `full_time` |
|---|---|---|---|
| 想吵架 | 0.67 | 1 | 2 |
| 被骂 | 0.56 | 1 | 2.33 |
| 打人、被打 | 0.28 | 0.5 | 1.17 |

### 迷路、习惯与性

另外六种会讲出来的插曲。它们都是 `short`，都不让她离线，也都不带图，每个世界都适用（见[下文](#她的世界)）：

| 种类 | 标签 | 类别 | 权重 | 冷却 | 持续 | 门槛 | 提示 |
|---|---|---|---|---|---|---|---|
| `got_lost` | 迷路了 | `short` | 3 | 48 小时 | 1 小时 | 有 `short_trip`、`long_trip`、`hometown_visit` 或 `traveling_together` 正在进行 | `（你刚迷了路，找不到要去的地方。）`；`traveling_together` 期间是 `（你们一起出来玩，刚迷了路。）` |
| `drinking` | 在喝酒 | `short` | 2 | 12 小时 | 30 分钟 | `alcoholic` 为 `true` | `（你正在喝酒。）` |
| `smoking` | 在抽烟 | `short` | 2 | 12 小时 | 30 分钟 | `smoking` 为 `true` | `（你正在抽烟。）` |
| `smoking_weed` | 在抽大麻 | `short` | 2 | 12 小时 | 30 分钟 | `drug` 为 `true` | `（你正在抽大麻。）` |
| `just_have_sex` | 刚做完爱 | `short` | 1 | 48 小时 | 30 分钟 | 亲密度档 3 | `（你刚和人做完爱。）` |
| `masturbating` | 自慰中 | `short` | 1 | 24 小时 | 30 分钟 | `sex_addict` 为 `true`，并且亲密度档 3 | `（你正在自慰。）` |

`got_lost` 需要背景（见[上文](#同一时间一件插曲一个背景)）：
在她自己的旅行里，提示像背景里抽到的任何插曲一样，先说旅行的状态（`（你正在短途旅行。你刚迷了路，找不到要去的地方。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）`）；
和用户一起旅行时，迷路的是他们两个人，提示也不说对方当时不在场（见[她怎么讲出来](#她怎么讲出来)）。`lucky` 为 `true` 时它的权重是三分之一，`false` 时 3 倍（见[角色设置](#角色设置)）。

习惯类事件跟着习惯键走（见[角色设置](#角色设置)）：卡上写了她喝酒、抽烟或抽大麻，她才会抽到对应的那一种；`high` 的
`indulgence` 让这三种各自权重乘 3（见[下文](#1-需求给种类加权)）。咖啡、美食和奶茶没有对应的事件。

`just_have_sex` 是她生活里的性，事后讲出来：跟谁由她自己说。它只看档位，不查性向是否相容。`having_sex` 是她事后才解释的那段离线，
只对 `sex_addict` 为 `true` 的角色抽取；其他角色只有 `just_have_sex`，从档 3 起。`sex_addict` 让 `just_have_sex` 权重为 3 倍或三分之一，
和对 `sudden_desire` 一样；她还是处女期间，它的权重为五分之一，和 `having_sex` 一样，两种里任何一种的第一条行（或 `having_sex_together` 的第一条行）都会结束她的处女身份
（见[角色设置](#角色设置)）。前任发来消息、突然很想要、脱给对方看，都会让它更容易出现；它又和 `having_sex` 一样让验孕虚惊更容易出现；
突然很想要也会让 `masturbating` 更容易出现（见[关联系数](#关联系数)）。

住院和术后期间，她不喝酒、不抽烟、不抽大麻、不做爱，也不在旅途中，所以不会迷路；自慰照样会有。
和用户一起旅行期间不抽 `just_have_sex`：她和用户在一起。

`just_have_sex` 和 `masturbating` 带成人题材，只对部分用户提供这类内容的调用方把它们排除。

### 没赶上车

| 种类 | 标签 | 类别 | 权重 | 冷却 | 时长 | 门槛 | 提示 |
|---|---|---|---|---|---|---|---|
| `missed_ride` | 没赶上车 | `short` | 3 | 48 小时 | 1 小时 | 有 `business_trip`、`short_trip`、`long_trip`、`hometown_visit` 或 `traveling_together` 正在进行 | `（你刚没赶上车。）`；`traveling_together` 期间为 `（你们一起出来玩，刚没赶上车。）` |

会讲出来，不离线，不带图，每个世界都有（马车也是车）。和 `got_lost` 不同，出差也算。`lucky` 对它的加权和对 `got_lost`、`got_bumped` 一样：`true` 时三分之一，`false` 时 3 倍。

### 上厕所

| 种类 | 标签 | 类别 | 权重 | 冷却 | 时长 | 门槛 | 提示 |
|---|---|---|---|---|---|---|---|
| `using_toilet` | 上厕所中 | `short` | 1 | 12 小时 | 30 分钟 | 她不是机器（见[角色设置](#角色设置)），而且她的世界不是 `no_toilets`（见[世界规则](#世界规则)） | `（你正在上厕所。）` |

会讲出来，不离线，不带图，除 `no_toilets` 外每个世界都有，没有亲密度门槛。她照常回复。它是室内种类，所以 `outdoorsy` 会缩放它（见[下文](#户外还是室内)）；
没有任何背景会排除它，没有事件让它更容易出现，也没有需求系数作用于它。

### 化妆与换衣服

| 种类 | 标签 | 类别 | 权重 | 冷却 | 时长 | 门槛 | 世界 | 提示 |
|---|---|---|---|---|---|---|---|---|
| `doing_makeup` | 在化妆 | `short` | 2 | 24 小时 | 30 分钟 | `art_metadata.gender` 为 `"female"` | 每个世界 | `（你正在化妆。）`；`traveling_together` 期间为 `（你们一起出来玩，正在化妆。）` |
| `changing_clothes` | 在换衣服 | `short` | 2 | 12 小时 | 30 分钟 | `art_metadata.gender` 为 `"female"` | 除 `unclothed` 外每个世界 | `（你正在换衣服。）`；`traveling_together` 期间为 `（你们一起出来玩，正在换衣服。）` |

两者都会讲出来，不离线，自己那条消息不带图，也不用 `emotional` 语气讲。她自己的背景进行期间，提示像每件插曲一样先说背景。
两者都是室内种类，所以 `outdoorsy` 会缩放它们（见[户外还是室内](#户外还是室内)）；没有任何背景会排除它们，住院也不会，没有事件让它们更容易出现，也没有需求系数作用于它们。
`changing_clothes` 和 `strip` 一样，除 `unclothed` 外每个世界都适用（见[没有衣服的世界](#没有衣服的世界)）。

**每张图里都解开一半。** 两者之一是她的前景时，她的衣服解开一半，和被用户的 `fkk` 解开一半的事件一样：图里 `[此刻穿着]` 和她回复的穿着一行里，
她的穿着读作她本来会穿的那一行后面接 `，解开了一半`，没有那一行时读 `衣服，解开了一半`；什么都没穿、半裸和已经解开一半的那一行保持原样。
1:1 回合、群聊发言人的回合、她自己发出的消息都是如此。它不看是哪一对：相容不相容、chemistry 在哪一档，她都解开一半。这两种行不存 `fkk`，
`[此刻状态]`、`正在经历` 和判官读到的是不带 fkk 后缀的标签（在化妆、在换衣服）。图存下的穿着、它审计行的 `inputs.clothing` 和场景状态记的是那一行本身，和每个 `fkk` 一样。

- **`decorum`。** `art_metadata.decorum` 为 `love` 的角色，在 `doing_makeup` 进行期间不解开：她照没有事件时那样穿着。`changing_clothes` 不管 `decorum`
  怎么写都让她解开一半；`neutral`、`dislike` 和不写，两者都不改变。
- **事件 `fkk` 的回合规则照旧。** 被接受的 `ask_wear` 给她定穿着的那一轮，由这次请求自己的 `fkk` 决定，插曲不管；激情组的动作给她定穿着的那一轮，解开一半不适用。
  开始一个一起做的动作会结束插曲，解开一半也随之结束。两者之一让她解开一半时提出的、带 `remain_clothing: true` 的 `sex_together`，让她保持原样，解开一半（见[激情组](#激情组)）。
- **`unclothed`。** 在那里她是 什么都没穿，什么都不会把她解开（见[没有衣服的世界](#没有衣服的世界)）。

### 下雨和下雪

| 种类 | 标签 | 类别 | 权重 | 冷却 | 时长 | 门槛 | 提示 |
|---|---|---|---|---|---|---|---|
| `raining` | 外面在下雨 | `short` | 2 | 24 小时 | 1 小时 | 她的世界不是 `undersea` | `（外面下雨了。）`；`traveling_together` 期间为 `（你们一起出来玩，外面下雨了。）` |
| `thundering` | 外面在打雷 | `short` | 2 | 24 小时 | 30 分钟 | 她最新的事件（不论种类）是 `raining`，并且在这次抽取之前 1 小时以内结束 | `（外面打雷了。）`；`traveling_together` 期间为 `（你们一起出来玩，外面打雷了。）` |
| `snowing` | 外面在下雪 | `short` | 1 | 48 小时 | 1 小时 | 她钟表上的月份是十二月、一月或二月 | `（外面下雪了。）`；`traveling_together` 期间为 `（你们一起出来玩，外面下雪了。）` |

会讲出来，不离线，不带图，除 `undersea` 外每个世界都有，没有亲密度门槛，也不用 `emotional` 语气讲。三者都是中性的，既不算户外也不算室内，
所以 `outdoorsy` 不动它们（见[户外还是室内](#户外还是室内)）。没有任何背景会排除它们：她在医院的窗口也看得到下雨，提示像每件插曲一样先说背景：
`（你正在住院。外面下雨了。）`。没有事件让下雨或下雪更容易出现，也没有需求系数作用于这三种。

**打雷跟在下雨之后。** 插曲进行期间不会抽取，而 `raining` 就是插曲，所以只有刚下完雨、而且下雨仍是她最新的事件时才会打雷。
在那一小时里，`raining` 是 `thundering` 在线的先行事件，`thundering` 的权重于是变成 6（见[关联系数](#关联系数)）。在调用方的 `kinds` 里点名 `thundering` 也不会去掉它的门槛。
它没有季节。

**下雪有季节。** `snowing` 只在她钟表上的十二月、一月和二月抽取：她的钟表是 `art_metadata.timezone`，没有时用请求的 `user_timezone`，
再没有用 `Asia/Singapore`。其余月份它没有资格，不管调用方的 `kinds` 怎么写。engine 不知道她在哪个半球、是什么气候，
所以南半球或热带的角色在这几个月也会下雪。`raining` 没有季节。

**雨下个不停的世界。** 在 `always_raining` 里，`raining` 在 `short` 内部的权重是 3 倍，`snowing` 任何月份都不会抽到，不管调用方的 `kinds` 怎么写
（见[世界规则](#世界规则)）。它的冷却和时长和别处一样，打雷也照样跟在后面。

**海底没有天气。** 她的世界里有 `undersea` 时，这三种任何月份都不会抽到，不管调用方的 `kinds` 怎么写（见[世界规则](#世界规则)）。

### 灵光一闪与创作

| 种类 | 标签 | 类别 | 权重 | 冷却 | 时长 | 场所 | 提示 |
|---|---|---|---|---|---|---|---|
| `flash_of_inspiration` | 灵光一闪 | `short` | 2 | 24 小时 | 30 分钟 | 中性 | `（你突然灵光一闪，有了个点子。）`；`traveling_together` 期间为 `（你们一起出来玩，你突然灵光一闪，有了个点子。）` |
| `creating` | 在创作 | `short` | 2 | 24 小时 | 1 小时 | 室内 | `（你正在创作。）`；`traveling_together` 期间为 `（你们一起出来玩，你正在创作。）` |

两种都会讲出来，不离线，自己的消息不带图，每个世界都有，没有门槛，也不用 `emotional` 语气讲。她自己的背景进行期间，提示像每件插曲一样先说背景：
`（你正在短途旅行。你正在创作。）`。提示只说事实，细节由她自己说：是什么点子，在做什么。`creating` 算室内，所以 `outdoorsy` 会给它加权
（见[户外还是室内](#户外还是室内)）；没有任何背景会排除这两种，住院也不会，也没有需求系数作用于它们。

**有了点子就动手。** 在线的 `flash_of_inspiration` 让 `creating` 的权重变成 3 倍（见[关联系数](#关联系数)）。这不是门槛：`creating` 自己也会被抽到。

**人人都是艺术家的世界。** 在 `artists` 里两种在 `short` 内部的权重都是 3 倍（见[世界规则](#世界规则)），所以在那里、点子还在线时抽到的 `creating` 权重是 18。

### 电视、广播和报纸

| 种类 | 标签 | 类别 | 权重 | 冷却 | 时长 | 场所 | 提示 |
|---|---|---|---|---|---|---|---|
| `watching_tv` | 在看电视 | `short` | 2 | 12 小时 | 1 小时 | 室内 | `（你正在看电视。）` |
| `listening_to_radio` | 在听广播 | `short` | 2 | 24 小时 | 30 分钟 | 中性 | `（你正在听广播。）` |
| `reading_newspaper` | 在看报纸 | `short` | 1 | 24 小时 | 30 分钟 | 中性 | `（你正在看报纸。）` |

三种都会讲出来，不离线，自己的消息不带图，没有门槛，也不用 `emotional` 语气讲。它们是状态，所以提示不以「对方当时不在场」那两句收尾（见[她怎么讲出来](#她怎么讲出来)），
`traveling_together` 期间也没有自己的提示。她自己的背景进行期间，提示像每件插曲一样先说背景：`（你正在住院。你正在看电视。）`。
提示只说事实，细节由她自己说：在放什么，哪个台，报上写了什么。`watching_tv` 算室内，所以 `outdoorsy` 会给它加权
（见[户外还是室内](#户外还是室内)）；没有任何背景会排除这三种，也没有需求系数作用于它们。

**绑定世界。** 每一种只在有它的世界里抽取，和 `gaming` 一样（见[她的世界](#她的世界)）：有电子游戏的地方就有电视，另加 `atompunk`；
有电视的地方就有广播，另加广播年代的几个世界、废土和 `frozen`；报纸在 `modern` 和 `nature` 两个大类里（`frozen` 和 `drowned_world` 除外），另加 `steampunk` 和 `atompunk`。逐个世界的表见[她的世界](#她的世界)。

**住院的时候。** 在线的 `hospitalized` 或 `post_surgery` 让这三种的权重各变成 3 倍，和 `reading`、`gaming` 一样（见[关联系数](#关联系数)）。

**角色卡键。** `tv` 给 `watching_tv` 加权，`radio` 给 `listening_to_radio` 加权：`love` 时 3 倍，`dislike` 时三分之一（见[角色设置](#角色设置)）。
没有键读 `reading_newspaper`：`reading` 说的是书。

### 想玩水与想游泳

| 种类 | 标签 | 类别 | 权重 | 冷却 | 时长 | 场所 | 提示 |
|---|---|---|---|---|---|---|---|
| `want_to_play_water` | 想去玩水 | `short` | 1 | 72 小时 | 1 小时 | 户外 | `（你现在很想去玩水。）` |
| `want_to_swim` | 想去游泳 | `short` | 1 | 72 小时 | 1 小时 | 中性 | `（你现在很想去游泳。）` |

两种都会讲出来，不离线，自己的消息不带图，没有门槛，也不用 `emotional` 语气讲。它们是念头，和 `want_to_see_sea` 一样：提示不以「对方当时不在场」那两句收尾，
`traveling_together` 期间也没有自己的提示。两种每个世界都有，`undersea` 也有，也不读任何需求。`want_to_play_water` 算户外，所以 `outdoorsy` 会给它加权
（见[户外还是室内](#户外还是室内)）；没有任何背景会排除这两种，住院也不会。

`water` 为 `love` 时两种都是 3 倍，`dislike` 时三分之一（见[角色设置](#角色设置)）。这个念头不引出别的事：没有事件让它们更容易出现，她也不会因此提出任何请求。

### 交通工具

八种 `mid` 种类说她正坐什么走，都只在旅行进行期间抽取：

| 种类 | 标签 | 权重 | 冷却 | 时长 | 世界 | 提示 | `traveling_together` 期间 |
|---|---|---|---|---|---|---|---|
| `on_a_boat` | 在船上 | 1 | 48 小时 | 1–2 小时 | 每个世界 | `（你正在坐船。）` | `（你们一起出来玩，正在坐船。）` |
| `on_a_cruise` | 在游轮上 | 1 | 48 小时 | 2–4 小时 | 绑定（见下） | `（你正在游轮上。）` | `（你们一起出来玩，正在游轮上。）` |
| `on_a_bus` | 在坐大巴 | 1 | 48 小时 | 2–4 小时 | 绑定（见下） | `（你正在坐大巴。）` | `（你们一起出来玩，正在坐大巴。）` |
| `on_a_train` | 在坐火车 | 1 | 48 小时 | 2–4 小时 | 绑定（见下） | `（你正在坐火车。）` | `（你们一起出来玩，正在坐火车。）` |
| `on_a_plane` | 在飞机上 | 1 | 48 小时 | 2–4 小时 | 绑定（见下） | `（你正在飞机上。）` | `（你们一起出来玩，正在飞机上。）` |
| `driving` | 在开车 | 1 | 48 小时 | 1–3 小时 | 绑定（见下） | `（你正在开车。）` | `（你们一起出来玩，正开车在路上。）` |
| `on_a_taxi` | 在出租车上 | 1 | 48 小时 | 1 小时 | 绑定（见下） | `（你正在出租车上。）` | `（你们一起出来玩，正在出租车上。）` |
| `on_a_carriage` | 在马车上 | 1 | 48 小时 | 1–3 小时 | 绑定（见下） | `（你正在马车上。）` | `（你们一起出来玩，正在马车上。）` |

任何旅行都算，出差也在内；只有 `on_a_cruise` 例外，它只在 `short_trip`、`long_trip`、`hometown_visit` 或 `traveling_together`
期间出现。她自己的旅行中，提示先说旅行：`（你正在短途旅行。你正在坐火车。）`。八种都会讲出来，不离线，不带图，算户外；
除了要在旅行中，没有别的门槛，各自有自己的冷却，所以同一趟旅行里可以先坐飞机再坐火车。它们是 `mid`，都可以写进 `prefer_events`。

**她在交通工具上时的一起类动作。** 这八种之一是她的前景事件时，一起类动作在判官之前就被拒绝，不扣档（与经期规则拒绝时一样），
也绝不会顶掉这趟行程。有两种交给判官决定，判官知道她在哪：`sex_together` 与 `custom_together`。被接受时，事件写在行程旁边，只占一秒，不结束任何事件：
她仍在交通工具上，回复与图读到的也还是这个状态，而她的经历里记下了这件事（第一次、`pregnancy_scare` 的加权、这件事对她需求的影响）。
`on_the_way` 与 `on_the_road` 不点名交通工具，照旧像别的事件一样会被打断。

这八种是[中景](#中景)种类，但从不退到后面：它们只在旅行中抽取，旅行先于这趟行程结束时，它照样留在前景、照样受这条规则保护。
有背景在进行时，前景里的 `temp_work` 受同一条规则保护，另外还挡住约会和她的几种请求（见[中景](#中景)）。

对 `modern` 的角色，它们取代了 `on_the_road`：前六种加起来的权重等于 `on_the_road` 在休闲旅行里的权重，出差时是它的六分之五，出租车再加在上面。
她抽哪几种，由她的世界决定（见[她的世界](#她的世界)）。除了每个世界都有的 `on_a_boat`，她坐的是：

- `modern`、`cyberpunk`、`video_game`、`space`、`deep_space`、`mecha_war`、`communist_utopia`、`wartime_spy`、`rebuilding`、`outbreak`、`boom_years`、`beastfolk_town`，以及单独写的、除 `ancient` 和 `nature` 外的每个前提：`modern` 角色的六种交通工具（`on_a_cruise`、`on_a_bus`、`on_a_taxi`、`on_a_train`、`on_a_plane`、`driving`）；
- `upheaval`、`great_depression`：这六种，再加 `on_a_carriage`；
- `nature`、`steppe`、`seaside` 和 `dream`：这六种，再加 `on_the_road` 和 `on_a_carriage`；
- `monster_trainer`：`on_the_road`，以及这六种里除 `on_a_plane` 外的每一种；
- `remote_island`：`on_the_road`、`on_a_cruise`、`on_a_bus`、`on_a_taxi`、`driving`；
- `wild_west`：`on_the_road`、`on_a_carriage`、`on_a_cruise`、`on_a_train`；
- `steampunk`、`atompunk`、`industrial_revolution`：`on_a_train`、`on_a_cruise`、`on_a_carriage`；
- `digital`：`on_a_train`、`driving`；
- `wasteland`、`frozen`：`on_the_road`、`driving`；
- `drowned_world`：`on_a_cruise`；
- `last_train`：`on_a_train`；
- `wizard_school`：`on_the_road`、`on_a_carriage`、`on_a_train`；
- `paleolithic`、`dawn_of_creation`、`rainforest`、`dinosaur_age`：`on_the_road`；
- `fantasy` 大类的其余每个世界，以及单独写的 `ancient`：`on_the_road`、`on_a_carriage`。

每种都保留自己的权重：不会为了让一个世界的交通工具加起来和另一个世界相等而重新缩放。

**晕车。** `carsick` 为 `true` 的角色，`on_a_bus`、`on_a_taxi` 和 `on_a_carriage` 的提示在括号里末尾多一句 `你晕车了，有点难受。`：
`（你正在坐大巴。你晕车了，有点难受。）`，她自己旅行时是 `（你正在短途旅行。你正在坐大巴。你晕车了，有点难受。）`，
`traveling_together` 期间是 `（你们一起出来玩，正在坐大巴。你晕车了，有点难受。）`。别的种类的提示都不读这个键：`driving`、`on_a_train`、`on_a_plane`、
`on_a_boat`、`on_a_cruise`、`on_the_road`、`missed_ride` 都不读，一起做的动作也不读。标签和权重不变：她坐车的频率照旧，自己开车时也不晕车。

### 她的世界

`art_metadata.setting` 说她生活在哪个世界，共八十四个词；`modern` 是默认值，其他值也按它读。**世界只决定她生活在哪一种背景里。**
没有哪个词是今天的某个国家、地区或城市；更细的世界观写在卡的 `backstory` 里，或写在 [World system 的世界观](world-system.zh.md#世界观worldview)里：
今天的角色就是 `modern`，靠土地过日子的是 `nature`、`steppe` 或 `seaside`，具体的地方写进 `backstory`，她的时钟用 `timezone` 定。
八十四个词里五十七个是地点，二十七个是前提（见[多个世界](#多个世界)）。
每个世界是什么样的，见[角色卡](eros-character/eros-character-v2.0.md#the-worlds)。`setting` 也可以是由其中几个词组成的数组，最多五个地点、八个前提：她同时生活在这几个世界里
（见[多个世界](#多个世界)）。本节从这里到那个小标题之前，说的都是只写一个世界的卡。

有三十三个种类绑定世界：

- **现代的种类：** `police_encounter`、`showering`、`taking_selfie`、`gaming`、`watching_show`、`business_trip`、`hospitalized`、`post_surgery`、
  `temp_work`、`want_to_quit_job`、`on_a_cruise`、`on_a_bus`、`on_a_taxi`、`on_a_train`、`on_a_plane`、`driving`、`saw_bag`、`saw_clothes`、
  `out_shopping`、`admiring_art`、`cycling_together`、`disco_together`、`hot_tub_together`、`house_viewing_together`、`on_high_speed_rail_together`、`at_internet_cafe_together`；
- **三种媒体种类：** `watching_tv`、`listening_to_radio`、`reading_newspaper`；
- **另外四种：** `on_the_road`、`on_a_carriage`、`fighting_together`、`car_buying_together`。

`strip`、`streaking` 和 `changing_clothes` 除 `unclothed` 外每个世界都适用（见[没有衣服的世界](#没有衣服的世界)）。其余种类每个世界都适用。不在她那个世界清单上的种类不会对她抽出，
不管请求的 `kinds` 或她的 `prefer_events` 怎么写。

**五个大类。** 每个世界属于一个大类，大类带着它那些世界共有的那部分清单：

| 大类 | 规则 | 世界 | 基础清单 |
|---|---|---|---|
| `modern` | 工业革命及之后，工业革命本身也算 | 十二个地点：`modern`、`monster_trainer`、`industrial_revolution`、`communist_utopia`、`dream`、`wartime_spy`、`upheaval`、`rebuilding`、`outbreak`、`boom_years`、`great_depression`、`beastfolk_town`；以及二十五个前提：`unclothed`、`technocracy`、`alien_arrival`、`uncanny_powers`、`artists`、`philosophers`、`economists`、`eternal_night`、`eternal_day`、`survival_crisis`、`crime_city`、`police_state`、`penguin_rule`、`time_currency`、`drinkers`、`eros_first`、`no_underwear`、`no_outerwear`、`leaf_clothes`、`no_firearms`、`always_raining`、`no_toilets`、`undersea`、`no_contraception`、`jianghu` | 现代的种类、三种媒体种类、`car_buying_together` |
| `fantasy` | 奇幻，以及工业革命之前的每个时代；古代的那些世界是借用历史背景的文学性古代，不是历史还原 | 二十九个地点：`fantasy`、`medieval`、`renaissance`、`age_of_discovery`、`mmorpg`、`ancient_rome`、`ancient_greece`、`ancient_egypt`、`paleolithic`、`shang`、`battle_maidens`、`wizard_school`、`dawn_of_creation`、`dark_age`、`rainforest`、`harmony`、`body_cult`、`arabian_nights`、`ninja_village`、`fairy_tale`、`vikings`、`vedic`、`mesopotamia`、`dinosaur_age`、`atlantis`、`slave_feudal`、`silk_road`、`mesoamerica`、`land_of_the_dead`；以及前提 `ancient` | `on_the_road`、`on_a_carriage`、`fighting_together` |
| `scifi` | 科幻和蒸汽朋克，废土也算 | `wasteland`、`steampunk`、`space`、`last_train`、`atompunk`、`deep_space`、`mecha_war` | `police_encounter`、`showering`、`watching_show`、`business_trip`、`hospitalized`、`post_surgery`、`temp_work`、`want_to_quit_job`、`on_a_cruise`、`on_a_train`、`saw_bag`、`saw_clothes`、`out_shopping`、`admiring_art`、`cycling_together`、`house_viewing_together`、`on_a_carriage`、`car_buying_together` |
| `cyber` | 赛博朋克，以及电子游戏里的世界 | `cyberpunk`、`digital`、`video_game` | 现代的种类、`watching_tv`、`listening_to_radio`、`fighting_together`、`car_buying_together` |
| `nature` | 靠土地过日子：耕种、放牧、打渔、打猎和林业撑起生活。可以有现代科技，可以沾一点奇幻，也可以是文明崩塌之后；总体上接近现代 | 六个地点：`steppe`、`drowned_world`、`frozen`、`seaside`、`remote_island`、`wild_west`；以及前提 `nature` | 现代的种类去掉 `disco_together`、`hot_tub_together`、`on_high_speed_rail_together`、`admiring_art` 和 `house_viewing_together`；再加三种媒体种类、`on_the_road`、`on_a_carriage`、`car_buying_together` |

`setting` 不写或是不认识的词时读作 `modern`，大类也就是 `modern`。大类只由 `setting` 推出：它不是角色卡键，不在请求和响应里。它也不进任何 prompt，
只有 nature 大类例外：它的地点和前提带两个效果（见[世界规则](#世界规则)）。工业之前的世界不管气质如何都归 `fantasy` 大类：
`rainforest`、`paleolithic`、`dawn_of_creation`、`vikings` 和 `dinosaur_age` 不属于 nature 大类，那个大类的清单里有手机和飞机。
`ancient` 和 `nature` 是前提：它们的大类写的是各自单独写时的清单，也是她的世界里没有地点时各自给出的清单（见[多个世界](#多个世界)）。

**每个世界的清单**是它那个大类的基础清单，加上它添的种类，减去它去掉的种类。只有 `dream` 不这样写：它有全部三十三种。

| 世界 | 添 | 去掉 |
|---|---|---|
| `modern`、`technocracy`、`alien_arrival`、`artists`、`philosophers`、`economists`、`eternal_night`、`eternal_day`、`survival_crisis`、`beastfolk_town`、`police_state`、`penguin_rule`、`time_currency`、`drinkers`、`eros_first`、`no_underwear`、`no_outerwear`、`leaf_clothes`、`no_firearms`、`always_raining`、`no_toilets`、`undersea`、`no_contraception` |  |  |
| `monster_trainer` | `on_the_road`、`fighting_together` | `on_a_plane` |
| `industrial_revolution` | `on_a_carriage` | `taking_selfie`、`gaming`、`at_internet_cafe_together`、`on_a_bus`、`on_a_taxi`、`on_a_plane`、`driving`、`disco_together`、`hot_tub_together`、`on_high_speed_rail_together`、`watching_tv`、`listening_to_radio` |
| `communist_utopia` |  | `police_encounter`、`saw_bag`、`saw_clothes`、`out_shopping`、`house_viewing_together`、`want_to_quit_job`、`car_buying_together` |
| `wartime_spy` | `fighting_together` | `taking_selfie`、`gaming`、`at_internet_cafe_together`、`disco_together`、`hot_tub_together`、`on_high_speed_rail_together`、`watching_tv` |
| `unclothed` |  | `saw_clothes` |
| `upheaval`、`great_depression` | `on_a_carriage` | `wartime_spy` 去掉的那些 |
| `rebuilding` |  | `wartime_spy` 去掉的那些 |
| `uncanny_powers`、`outbreak`、`crime_city`、`jianghu` | `fighting_together` |  |
| `boom_years` |  | `taking_selfie` |
| `fantasy`、`battle_maidens`、`dark_age`、`ninja_village`、`vikings` |  |  |
| `ancient`、`medieval`、`harmony`、`fairy_tale`、`vedic`、`slave_feudal`、`mesoamerica`、`land_of_the_dead` | `watching_show` |  |
| `renaissance` | `watching_show`、`business_trip`、`temp_work`、`want_to_quit_job`、`saw_bag`、`saw_clothes`、`out_shopping`、`admiring_art`、`house_viewing_together` |  |
| `age_of_discovery`、`silk_road` | `renaissance` 添的那些 |  |
| `mmorpg` | `watching_show`、`saw_bag`、`saw_clothes`、`out_shopping` |  |
| `ancient_rome`、`ancient_greece`、`ancient_egypt`、`body_cult`、`arabian_nights`、`mesopotamia` | `renaissance` 添的那些，再加 `showering` |  |
| `paleolithic`、`dawn_of_creation`、`rainforest`、`dinosaur_age` |  | `on_a_carriage` |
| `shang` | `watching_show`、`showering` |  |
| `wizard_school` | `on_a_train`、`watching_show`、`saw_bag`、`saw_clothes`、`out_shopping`、`showering` |  |
| `atlantis` | `renaissance` 添的那些，再加 `showering` | `fighting_together` |
| `wasteland` | `driving`、`on_the_road`、`fighting_together`、`listening_to_radio` | 基础清单里除 `cycling_together`、`car_buying_together` 之外的每一种 |
| `steampunk` | `reading_newspaper` |  |
| `atompunk` | `watching_tv`、`listening_to_radio`、`reading_newspaper` |  |
| `space` | `taking_selfie`、`gaming`、`at_internet_cafe_together`、`on_a_bus`、`on_a_taxi`、`on_a_plane`、`driving`、`disco_together`、`hot_tub_together`、`on_high_speed_rail_together`、`fighting_together`、`watching_tv`、`listening_to_radio` | `on_a_carriage` |
| `last_train` | `fighting_together` | `business_trip`、`on_a_cruise`、`saw_bag`、`saw_clothes`、`out_shopping`、`admiring_art`、`cycling_together`、`house_viewing_together`、`on_a_carriage`、`car_buying_together` |
| `deep_space`、`mecha_war` | `space` 添的那些 | `on_a_carriage` |
| `cyberpunk`、`video_game` |  |  |
| `digital` |  | `hospitalized`、`post_surgery`、`on_a_cruise`、`on_a_bus`、`on_a_taxi`、`on_a_plane`、`saw_bag`、`saw_clothes`、`out_shopping`、`admiring_art`、`cycling_together`、`house_viewing_together` |
| `steppe`、`nature`、`seaside` |  |  |
| `drowned_world` | `fighting_together` | 基础清单里除 `on_a_cruise` 之外的每一种 |
| `frozen` | `fighting_together` | 基础清单里除 `driving`、`cycling_together`、`on_the_road`、`car_buying_together`、`listening_to_radio` 之外的每一种 |
| `remote_island` |  | `on_a_plane`、`on_a_train`、`business_trip`、`on_a_carriage` |
| `wild_west` | `fighting_together` | `taking_selfie`、`gaming`、`at_internet_cafe_together`、`on_a_bus`、`on_a_taxi`、`on_a_plane`、`driving`、`watching_tv`、`listening_to_radio` |

所以 `drowned_world` 在这三十三种里只有 `on_a_cruise` 和 `fighting_together`，`frozen` 有 `cycling_together`、`driving`、`on_the_road`、`car_buying_together`、`listening_to_radio` 和 `fighting_together`，和 `wasteland` 的清单一样，`last_train` 有 `police_encounter`、`showering`、`watching_show`、`hospitalized`、`post_surgery`、`temp_work`、`want_to_quit_job`、`on_a_train` 和 `fighting_together`。`nature`、`steppe` 和 `seaside` 是同一份清单：它们的差别在场景任务读到的那一行。

**三种媒体种类**在上面几行里的分布：

| 种类 | 在哪些大类的基础清单里 | 谁添了它 | 谁去掉了它 |
|---|---|---|---|
| `watching_tv` | `modern`、`cyber`、`nature` | `space`、`deep_space`、`mecha_war`、`atompunk` | `industrial_revolution`、`wartime_spy`、`upheaval`、`rebuilding`、`great_depression`、`wild_west`、`frozen`、`drowned_world` |
| `listening_to_radio` | `modern`、`cyber`、`nature` | `space`、`deep_space`、`mecha_war`、`atompunk`、`wasteland` | `industrial_revolution`、`wild_west`、`drowned_world` |
| `reading_newspaper` | `modern`、`nature` | `steampunk`、`atompunk` | `frozen`、`drowned_world` |

`at_internet_cafe_together` 只在有 `gaming` 的世界里。有 `gaming` 的世界都有电视，`atompunk` 也有；`frozen` 留着广播；`wartime_spy`、`upheaval`、`rebuilding` 和 `great_depression` 有广播和报纸，没有电视。
前提叠在地点上时不带这三种里的任何一种，单独写时读它那个大类的基础清单，和每个绑定世界的种类一样（见[多个世界](#多个世界)）。

大类只是清单的写法，只有 nature 大类另外做事。`modern`、`scifi`、`cyber` 和 `nature` 四个大类里，除 `communist_utopia`、`drowned_world` 和 `last_train` 外每个世界都能买车，`industrial_revolution` 和 `wasteland` 也能；`fantasy` 大类里没有一个世界能买车。

角色的 `prefer_events` 里写了她的世界没有的种类，这一项不起作用。
`fighting_together`、`cycling_together`、`disco_together`、`hot_tub_together`、`house_viewing_together`、`on_high_speed_rail_together`、`at_internet_cafe_together` 和 `car_buying_together` 从不被抽到：写入的事件不属于她那个世界的一起做的动作，在判官之前就判为拒绝，而且不付任何代价，
所以用户的 `fight_together`、`cycle_together`、`disco_together`、`hot_tub_together`、`view_house_together`、`high_speed_rail_together`、`internet_cafe_together` 或 `buy_car_together`，只有世界里有对应事件的角色会答应（见[一起做的动作](#一起淋浴泡澡和蒸桑拿)）。
在 `unclothed` 里，用户的 `ask_wear`、`strip`、`ask_strip` 和送衣服的 `gift` 也这样被拒（见[没有衣服的世界](#没有衣服的世界)）；在 `no_toilets` 里用户的 `toilet_together`、在 `no_firearms` 和 `atlantis` 里递来的武器、在 `no_underwear`、`no_outerwear` 和 `leaf_clothes` 里世界不让穿的款式的 `ask_wear`，也都这样被拒（见[世界规则](#世界规则)）。

除了 `unclothed` 和 `battle_maidens` 对她的穿着和 `naturism` 键的影响，以及下面的[世界规则](#世界规则)，别的都不按世界区分。一个种类的提示、标签和措辞在每个世界都一样（`digital` 角色的提示说的也是火车），一个种类缺席的含义在每个世界都成立：
没有 `business_trip` 的角色从不出差上班，没有 `taking_selfie` 的角色不会自己发自拍，`on_a_cruise` 要在休闲旅行中。
世界的名字会进场景任务：[场景主管](model-config.zh.md#taskspde_scene--场景主管opt-in)和场景秘书共用的 `[角色]` 一行以它结尾：

| `setting` | 措辞 |
|---|---|
| `modern` | 世界：现代 |
| `fantasy` | 世界：奇幻 |
| `cyberpunk` | 世界：赛博朋克 |
| `wasteland` | 世界：末日废土 |
| `steampunk` | 世界：蒸汽朋克 |
| `digital` | 世界：电子未来，人人都是活在数据里的数字生命 |
| `monster_trainer` | 世界：精灵训练师 |
| `ancient` | 世界：古代 |
| `medieval` | 世界：中世纪 |
| `renaissance` | 世界：文艺复兴 |
| `age_of_discovery` | 世界：大航海时代 |
| `industrial_revolution` | 世界：工业革命 |
| `mmorpg` | 世界：网游里的冒险世界 |
| `steppe` | 世界：草原上的游牧人家，逐水草而居 |
| `ancient_rome` | 世界：古罗马 |
| `ancient_greece` | 世界：古希腊 |
| `ancient_egypt` | 世界：古埃及 |
| `paleolithic` | 世界：旧石器时代 |
| `shang` | 世界：酒池肉林的商朝 |
| `space` | 世界：外星人与武士同在的宇宙时代 |
| `communist_utopia` | 世界：共产主义大同世界 |
| `dream` | 世界：梦境，什么都可能发生 |
| `wartime_spy` | 世界：二战到冷战年代的特工世界 |
| `unclothed` | 世界：没有衣服存在的纪元 |
| `battle_maidens` | 世界：美斗士的大陆，斗士们不怕裸体 |
| `wizard_school` | 世界：巫师与魔法学校的世界，魔法藏在寻常人看不见的地方 |
| `technocracy` | 世界：理工至上，人人崇尚科学与数学，工程师与科学家说了算 |
| `upheaval` | 世界：礼崩乐坏、新旧时代交替的动荡年代 |
| `rebuilding` | 世界：战争刚结束、百废待兴的新时代 |
| `alien_arrival` | 世界：外星文明的舰队正在驶来，人类活在倒计时里 |
| `dawn_of_creation` | 世界：天地初开、万物刚被创造的时代 |
| `drowned_world` | 世界：陆地全部沉没，人类在海上漂流求生 |
| `uncanny_powers` | 世界：有人身怀奇异能力，在暗中对决的世界 |
| `artists` | 世界：人人都是艺术家的世界 |
| `philosophers` | 世界：人人都是哲学家的世界 |
| `economists` | 世界：人人都是经济学家的世界 |
| `dark_age` | 世界：文明衰落、蒙昧笼罩的黑暗时代 |
| `eternal_night` | 世界：太阳不再升起的永夜 |
| `eternal_day` | 世界：太阳永不落下的永昼 |
| `frozen` | 世界：冰封的世界，人类在冰雪里求生 |
| `rainforest` | 世界：雨林深处的部落生活 |
| `harmony` | 世界：大同世界，天下为公，讲信修睦 |
| `outbreak` | 世界：病毒爆发、丧尸横行的世界，人人都极爱干净 |
| `survival_crisis` | 世界：人类濒临灭绝，繁衍被看得高于一切 |
| `body_cult` | 世界：崇尚烟酒、草药与健身的城邦，人人自恋，乐于展示裸体，讲究妆容与体面，衣袍之下却是敞开的 |
| `last_train` | 世界：末日后的废土上，全人类都活在一列不停的列车里 |
| `boom_years` | 世界：经济腾飞的年代，人人爱钱，霓虹与 city pop 的都市 |
| `arabian_nights` | 世界：《一千零一夜》里的哈里发黄金时代 |
| `great_depression` | 世界：大萧条的年代，百业凋敝 |
| `crime_city` | 世界：犯罪率高的城市，人人爱冒险，也爱偷东西 |
| `beastfolk_town` | 世界：人与兽人混居的市井小城，日子邋遢散漫 |
| `ninja_village` | 世界：忍者的隐里 |
| `fairy_tale` | 世界：童话世界，公主、城堡与会说话的动物 |
| `vikings` | 世界：维京海盗的时代 |
| `vedic` | 世界：吠陀时代 |
| `mesopotamia` | 世界：两河流域的美索不达米亚 |
| `dinosaur_age` | 世界：恐龙横行的时代 |
| `atlantis` | 世界：亚特兰蒂斯，人人耽于享受：泡汤、按摩、桑拿、美酒、烟草与药草，没有武器，爱穿漂亮衣服，爱照镜子 |
| `slave_feudal` | 世界：奴隶制的封建社会，主人与奴隶界限分明 |
| `silk_road` | 世界：西域丝绸之路上的驼队与绿洲城邦 |
| `mesoamerica` | 世界：玛雅、阿兹特克的古文明城邦 |
| `land_of_the_dead` | 世界：亡灵的国度，逝者在节日里与家人团聚 |
| `atompunk` | 世界：原子朋克 |
| `deep_space` | 世界：人类在太空航行与定居的时代：深空飞船、星际舰队与月球基地 |
| `mecha_war` | 世界：人类驾驶巨型人形兵器迎击来敌的时代，从地球的要塞都市打到太空殖民地 |
| `nature` | 世界：大自然里的乡野人家，靠耕种、放牧、渔猎与山林为生 |
| `seaside` | 世界：海边与海岛的渔村，靠打渔与大海为生 |
| `remote_island` | 世界：与世隔绝的小岛 |
| `wild_west` | 世界：西部牛仔的年代 |
| `police_state` | 世界：警察国家，处处有人盯着 |
| `penguin_rule` | 世界：企鹅统治人类的世界 |
| `time_currency` | 世界：时间就是货币的世界，寿命可以买卖 |
| `drinkers` | 世界：人人爱喝酒、味觉灵敏的世界 |
| `eros_first` | 世界：性爱至上的世界，人人把欢爱看作头等大事 |
| `no_underwear` | 世界：没有人穿内衣的世界 |
| `no_outerwear` | 世界：没有人穿外衣的世界，只穿内衣、泳装、浴袍、浴巾和性感睡衣 |
| `leaf_clothes` | 世界：只能用树叶当衣服的世界 |
| `no_firearms` | 世界：没有热兵器的世界 |
| `always_raining` | 世界：雨下个不停的世界 |
| `no_toilets` | 世界：没有厕所的世界 |
| `undersea` | 世界：海底的水世界，人们生活在水下 |
| `no_contraception` | 世界：没有避孕措施的世界 |
| `jianghu` | 世界：江湖，人人讲义气 |
| `video_game` | 世界：电子游戏里的世界 |

`setting` 不写或是其他词的角色，那一行不写世界。写了多个世界的卡，在一个 `世界：` 后面把它们全部列出，用 ` + ` 连接（见[多个世界](#多个世界)）。
场景任务对她的世界只读这一行：写在 `backstory` 里的地方，回复和 World system 的导演读得到，场景主管读不到。

#### 没有衣服的世界

`unclothed` 里从来没有人穿过任何东西。它的清单是 `modern` 大类的基础清单去掉 `saw_clothes`；`strip`、`streaking` 和 `changing_clothes` 在其他每个世界都适用，
在这里也不会抽到，所以四个跟衣服有关的生活事件都不会出现。

**她什么都不穿。** 每张图，不论 1:1 回合的、群聊发言人的还是事件消息的，都以 什么都没穿 作为 engine 的那一行，盖过其他所有来源：
请求的 `outfit`、正在进行的事件，以及服装管家，它从来不会被问到。每个带穿着一行的回复 prompt 都读作
`- 此刻的穿着：什么都没穿`，群聊发言人的和她主动发的消息也一样。engine 写的其他行都不适用：没有泳装和桑拿的阶梯，
没有浴巾，没有外套，没有解开一半，没有带进水里的那一身，带 `remain_clothing: true` 的 `sex_together` 也没有可保留的穿着；
用户的 `fkk` 不改变她穿什么。图的审计行记下 什么都没穿，`clothing_source` 为 `engine`；她存下的穿着保持原样，
和 engine 写的每一行一样。

**用户不能提的请求。** `ask_wear`（带不带款式都算）、`strip`、`ask_strip` 和 `kind: clothing` 的 `gift`，都在判官之前被拒，
不问判官，有没有 LLM 判官都一样，而且不付任何代价，和她的世界没有的一起做的动作一样。
`give` 不会被拒：没有哪种 give 的物品是衣服。

**天然组。** 在这个世界里 `naturism` 键不管任何动作：天然组的一起做的动作不掷喜好，由判官决定。她的怕照样起作用：
`fear_heat` 时 `hot_spring_naked_together` 读作 `dislike`（见[她爱什么、不爱什么](#她爱什么不爱什么)）。
一起做的动作和它在天然组的对应动作，图里她都光着身子。

她的特质句（`decorum`、`underwear`、`fear_cold` 等）、卡上的 `wardrobe` 和 `[你的衣柜]` 都保持原样。

#### 美斗士的世界

`battle_maidens` 里的斗士们不怕被人看。它的清单是 `fantasy` 大类的基础清单：`on_the_road`、`on_a_carriage`、`fighting_together`。

**天然组。** 喜好那一掷读 `naturism` 的地方（天然组的每个一起做的动作，以及 `towel`、`leaves`、`leaf`、`foam`、`naked_apron` 的 `ask_wear`，
和 `underwear` 键为 `neutral` 时 `underwear` 的 `ask_wear`），`naturism` 为 `neutral` 或不写时读作 `love`：三次里两次她在判官之前就答应
（见[她爱什么、不爱什么](#她爱什么不爱什么)）。`love` 和 `dislike` 不变。判官之前就拒绝的规则照样先算，她的怕也照样把取值降一级：
`fear_heat` 时 `hot_spring_naked_together` 读作 `neutral`，由判官决定。

**并肩作战或切磋撕破她的衣服。** 开始 `fighting_together` 或 `sparring_together` 的那一回合，图里的 `[此刻穿着]` 和回复的穿着一行，是她本来会穿的那一行
后面接 `，在战斗中被撕破了大半`，不管是谁给她定的穿着，服装管家也算；没有那一行时读作 `衣服在战斗中被撕破了大半`。
什么都没穿 和外套那一行保持原样。图的审计 `inputs.clothing` 记的是没撕破的那一行；她存下的穿着是撕破的那一行（见[这一行会存下](#这一行会存下)），所以换衣服之前她一直是撕破的，已经撕破的那一行也不会再撕一遍。打猎什么都不撕破。

#### 世界规则

在清单和那一行之外，一个世界还可以带一条规则：一条禁令、对某个角色卡键的读法、给服装管家的一行、一个权重、对某个动作字段的读法，或叠在哪个地点上都带来的一个种类；nature 大类另有两个效果。其余每个世界就是它的清单和它那一行：那一行里说到那里的人怎样（自恋、妆容、抽烟、艺术、哲学），只通过这一行进场景任务，不挪任何权重、掷骰或门槛。没有哪个世界的设定会拿走她的决定权：不管那一行怎么写，仍由判官决定，她拒绝的代价也和别处一样。

**禁令。** 禁令说的是「某样东西不存在」。

| 世界 | 不存在的东西 | 后果 |
|---|---|---|
| `unclothed` | 衣服 | 见[没有衣服的世界](#没有衣服的世界) |
| `no_toilets` | 厕所 | `using_toilet` 从不被抽到，用户的 `toilet_together` 在判官之前被拒，不付任何代价，和世界里没有对应种类的动作一样 |
| `undersea` | 天气，以及可以去看的海 | `raining`、`snowing`、`thundering` 和 `want_to_see_sea` 从不被抽到。别的都不读它：想游泳、想玩水的念头和每个水里的动作都和别处一样 |
| `no_firearms` | 热兵器 | 递来 `gun` 的 `give` 在判官之前被拒，不付任何代价 |
| `atlantis` | 武器 | `fighting_together` 永远不适用，所以用户的 `fight_together` 在判官之前被拒，不付任何代价；递来 `knife` 或 `gun` 的 `give` 也一样。切磋和打猎照旧 |
| `no_underwear`、`no_outerwear`、`leaf_clothes` | 某几类衣服 | 见下面给服装管家的那一行 |

世界拒掉的 give 不问判官，有没有 LLM 判官都一样：实际生效的回应是 `refuse`，这次 give 不留任何东西，也不降任何一条线。在 `no_firearms` 里 `knife` 照常能送，两个世界里别的物品也都照常。只有 `no_toilets` 没有厕所：`paleolithic`、`rainforest` 和 `dawn_of_creation` 照样有。

**世界对角色卡键的读法。**

| 世界 | 键 | 读法 |
|---|---|---|
| `outbreak` | `hygienic` | 人人爱干净：不写时读作 `true`。卡上写了 `true` 或 `false` 的，照卡上写的 |
| `boom_years` | `loves_money` | 人人爱钱：读作 `true`，除非卡上写了 `false` |
| `body_cult` | `naturism` | 乐于展示身体：喜好那一掷里，`neutral` 或不写时读作 `love`，和 `battle_maidens` 完全一样。`battle_maidens` 的其余规则都不带过来：并肩作战或切磋什么都不撕破 |
| `drinkers` | `alcoholic` | 人人爱喝酒：不写时读作 `true`。卡上写了 `true` 或 `false` 的，照卡上写的 |
| `eros_first` | `sex_addict` | 不写时读作 `true`。卡上写了 `true` 或 `false` 的，照卡上写的 |
| `crime_city` | `risky` | 人人爱冒险：`neutral` 或不写时读作 `love`。卡上写了 `dislike` 的，照卡上写的 |
| `crime_city` | `loves_stealing` | 人人爱偷东西：读作 `true`，除非卡上写了 `false` |
| `jianghu` | `loyal` | 人人讲义气：读作 `true`，除非卡上写了 `false` |

每一条在读这个键的每个地方都成立。在 `outbreak` 里，卡上没写 `hygienic` 的角色，`showering`、`bathing`、`want_hot_spring` 和 `want_sauna` 的权重是 3 倍。在 `boom_years` 里，卡上没写 `loves_money` 的角色，回复 prompt 里有 你很爱钱。，`tip` 或递来的贵重物品三次里有两次在判官之前就收下（`jewelry`、`necklace`、`gem` 只在 `jewelry` 键为 `neutral` 时），用户的 `ask_treat_meal` 和 `ask_treat_milk_tea` 三次里拒绝两次（见[她爱什么、不爱什么](#她爱什么不爱什么)）。在 `drinkers` 里，卡上没写 `alcoholic` 的角色就是喝酒的人：这个键算进她的习惯，影响 `indulgence` 回升的快慢，`indulgence` 高时读作 很想喝一杯，她会抽到 `drinking`，递来的 `alcohol` 和 `drink_together` 不掷习惯那一次（见[角色设置](#角色设置)）。在 `eros_first` 里，卡上没写 `sex_addict` 的角色，`sudden_desire`、`strip`、`streaking` 和 `just_have_sex` 的权重是 3 倍，能抽到 `having_sex` 和 `masturbating`，`tones.erotic` 大于 0 时日常回合有八分之一的机会用 `erotic` 语气（见[她想要你的时候](#她想要你的时候)）。在 `crime_city` 里，两个键都没写的角色，回复 prompt 里有 你爱偷东西。，喜好那一掷凡是读 `risky` 的地方都把它读作 `love`（不戴套的 `sex_together` 照常和 `is_virgin` 合起来算），`commit_crime_together` 也读作 `love`（见[她爱什么、不爱什么](#她爱什么不爱什么)）；`police_encounter` 的权重是 3 倍，她也可能被捕（见[被捕](#被捕)）。在 `jianghu` 里，卡上没写 `loyal` 的角色，回复 prompt 里有 你很讲义气。，`fighting` 为中性时，用户的 `fight_together` 三次里有两次在判官之前就答应。

**给服装管家的一行。** 三个前提、nature 大类的每个地点和前提 `nature`，各给[服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)一行，写在它 payload 的 `[世界规则]` 一段里。三个前提的那一行是规矩，同时只留下一部分 `ask_wear` 款式（见[请她换衣服](#请她换衣服)）：

| 世界 | 给服装管家的那一行 | 还能请她换的 `ask_wear` 款式 |
|---|---|---|
| `no_underwear` | 这个世界没有人穿内衣 | 除 `underwear` 和 `lingerie` 外的每个款式 |
| `no_outerwear` | 这个世界的人只穿内衣、泳装、浴袍、浴巾或性感睡衣，不穿外衣 | `underwear`、`lingerie`、`sexy_pajamas`、`swimsuit`、`bathrobe`、`towel` |
| `leaf_clothes` | 这个世界的衣服只有树叶做的 | `leaves`、`leaf` |
| nature 大类的地点，以及 `nature` | 她生活在大自然里：穿着耐用、方便干活，跟着天气和时令走 | 每个款式 |

- **拒绝。** 请她换一个没留下的款式的 `ask_wear`，在判官之前被拒，不问判官，有没有 LLM 判官都一样，而且不付任何代价；款式所在分组的门槛和掷骰都轮不到。不带款式的请求从不被穿衣规矩拒绝。`custom` 在 `no_outerwear` 和 `leaf_clothes` 里被拒，在 `no_underwear` 里可以。
- **`no_underwear` 里的 `underwear` 键。** 这个键读的两种请求，`underwear` 和 `lingerie`，都先被世界拒掉，轮不到掷骰；服装管家的 `[穿衣倾向]` 不写这个键的那一行，她的回复 prompt 也不说这个键的那句话。只有 `no_underwear` 去掉它们：在 `no_outerwear` 和 `leaf_clothes` 里，两处都照常读这个键。
- **这一行不碰的东西。** `strip`、`ask_strip` 和送衣服的 `gift` 和别的世界一样。这一行不改写之前存下的穿着，也不改卡上自己的 `clothing` 文字。不开服装管家时，没有哪一行给她定穿着，拒绝照样成立。
- **`unclothed`。** 她的世界里有它时，根本不问服装管家，每个 `ask_wear` 都被拒（见[没有衣服的世界](#没有衣服的世界)）。

**权重。** 世界可以像角色键那样，在类别内部给某个种类加权；这个系数和别的系数相乘，不解除任何门槛。

| 世界 | 种类 | 权重 |
|---|---|---|
| `always_raining` | `raining` | 3 倍；`snowing` 任何月份都不会抽到（见[下雨和下雪](#下雨和下雪)） |
| `artists` | `flash_of_inspiration`、`creating` | 各 3 倍（见[灵光一闪与创作](#灵光一闪与创作)） |
| `no_contraception` | `pregnancy_scare` | 3 倍（见[虚惊](#虚惊)） |

**`no_contraception` 里的 `sex_together`。** 她的世界里有它时，不管请求带的 `protection` 是什么，`sex_together` 都按戴套收下：发送路由在存下动作之前清掉这个字段。之后每个读它的地方读到的都是普通的 `sex_together`：动作标记不提戴套与否，不对 `risky` 和 `is_virgin` 掷骰，goodwill 和 bond 给不戴套请求的加成都不适用，被接受时那一回合不加 `play`，历史路由不返回 `protection`，[按钮习惯](insights.zh.md#按钮习惯)里也不计作不戴套。判官照任何 `sex_together` 那样决定（见[激情组](#激情组)）。卡上加入这个前提之前存下的动作保持原样。这个前提不增加也不排除任何事件、动作或物品。

**叠在哪个地点上都能并肩作战。** `uncanny_powers`、`crime_city` 和 `jianghu` 有 `fighting_together`。这是前提叠在地点上时唯一带来的绑定世界的种类：她的世界里有其中任何一个，不管那些地点有没有，她都有它，所以用户的 `fight_together` 不会因为她的世界被拒。里面有 `atlantis` 时照样拿掉它（见[多个世界](#多个世界)）。

**nature 大类。** 她的世界是 nature 大类的地点（`steppe`、`seaside`、`remote_island`、`wild_west`、`drowned_world` 或 `frozen`）或前提 `nature` 时：

- **穿着。** 服装管家在 `[世界规则]` 里读到这个大类的那一行（见上表）。不拒绝任何 `ask_wear` 款式。
- **她怎么看过日子。** 她的回复 prompt 多一句特质句，排在最后：
  `你靠土地和时令过日子，看重实在的东西：收成、手艺、身边的人。`
  （见[特质句](eros-character/eros-character-v2.0.md#the-trait-sentences)）。语音提示词不带这一句，它本来就不带任何特质句。

别的大类都没有自己的效果。

#### 多个世界

`setting` 可以是由几个世界组成的数组，例如 `["shang", "unclothed"]`。她同时生活在这几个世界里：一个地点和它的时代，其余的叠在上面。

**怎么读数组。** engine 按卡上的顺序读数组，丢掉不认识的词、不是字符串的值和重复的词，然后在剩下的里面留下前五个地点和前八个前提，两边分开数。第六个地点或第九个前提就在它所在的位置被丢掉，排在它后面的成员照样读，所以 engine 能整个读下的数组最长十三个成员。留下的成员保持卡上的顺序，地点和前提照卡上写的那样交错排列。只剩一个时就是那个世界，和直接写那个词完全一样；
一个都不剩时读作 `modern`，和不写或写了不认识的词一样。engine 不会因为数组是别的长度而拒收卡片。

**地点和前提。** 一个世界要么是一个地点（一个时代、一片土地、一种题材），要么是一条前提：说事情是怎样的，可以叠在任何地点上。八十四个里有二十七个是前提：
`ancient`、`unclothed`、`technocracy`、`alien_arrival`、`uncanny_powers`、`artists`、`philosophers`、`economists`、`eternal_night`、`eternal_day`、`survival_crisis`、`crime_city`、`nature`、`police_state`、`penguin_rule`、`time_currency`、`drinkers`、`eros_first`、`no_underwear`、`no_outerwear`、`leaf_clothes`、`no_firearms`、`always_raining`、`no_toilets`、`undersea`、`no_contraception` 和 `jianghu`；
其余五十七个是地点。单独写时，前提和每个世界一样读，清单就是上面几张表给它的那份：`modern` 的，`unclothed` 再去掉 `saw_clothes`，`uncanny_powers`、`crime_city` 和 `jianghu` 再加 `fighting_together`；`ancient` 的是 `fantasy` 大类的基础清单加 `watching_show`，`nature` 的是 `nature` 大类的基础清单。放在多个世界里，它带来自己的那一行和自己的规则，不带清单，下表另说的除外。

**怎么合并。** 清单取并集，禁令优先，任何一个成员的规则都成立。禁令指说「某样东西不存在」的世界规则：衣服、厕所、天气、热兵器、武器，或某几类衣服（见[世界规则](#世界规则)）。

| 项目 | 多个世界时 |
|---|---|
| 绑定世界的种类 | 她的世界里有任何一个地点有它，就适用；前提不添种类，`uncanny_powers`、`crime_city` 和 `jianghu` 的打斗除外，所以 `["shang", "ancient"]` 是 `shang` 的清单，`["fantasy", "nature"]` 是 `fantasy` 的。里面一个地点都没有时，有 `ancient` 就是 `ancient` 的清单，没有 `ancient` 而有 `nature` 就是 `nature` 的，都没有就是 `modern` 的：时代先于生计，所以 `["ancient", "nature"]` 是 `ancient` 的清单 |
| 并肩作战（`uncanny_powers`、`crime_city`、`jianghu`） | 里面有其中任何一个，不管那些地点有没有，都有 `fighting_together`；同时有 `atlantis` 时没有 |
| 一个世界缺的东西 | 不算禁令：一个世界从大类基础清单里去掉的种类，只写它自己的清单。`fantasy` 没有飞机，`communist_utopia` 没有购物和警察；旁边放一个 `modern`，`modern` 有的它就有 |
| 没有衣服（`unclothed`） | 不管排在数组的哪个位置，都对全部成立，[没有衣服的世界](#没有衣服的世界)里的每一条都算：她在每条路径上都 什么都没穿；`strip`、`streaking`、`changing_clothes` 和 `saw_clothes` 从不被抽到，不管哪个地点有 `saw_clothes`；用户的 `ask_wear`、`strip`、`ask_strip` 和送衣服的 `gift` 在判官之前被拒，不付任何代价；`naturism` 键不管任何动作 |
| 没有厕所（`no_toilets`） | 对全部成立：`using_toilet` 从不被抽到，用户的 `toilet_together` 在判官之前被拒，不付任何代价 |
| 在海底（`undersea`） | 对全部成立：`raining`、`snowing`、`thundering` 和 `want_to_see_sea` 从不被抽到 |
| 没有热兵器（`no_firearms`） | 对全部成立：递来 `gun` 的 `give` 在判官之前被拒，不付任何代价 |
| 没有武器（`atlantis`） | 对全部成立：不管哪个地点有 `fighting_together`，它都不适用，有 `dream` 也一样，所以用户的 `fight_together` 被拒；递来 `knife` 或 `gun` 的 `give` 也被拒。都在判官之前，不付任何代价 |
| 穿衣规矩（`no_underwear`、`no_outerwear`、`leaf_clothes`） | 还能请她换的 `ask_wear` 款式，是里面每条规矩都留下的那些：`no_underwear` 加 `no_outerwear` 留下 `sexy_pajamas`、`swimsuit`、`bathrobe` 和 `towel`；`no_underwear` 加 `leaf_clothes` 留下 `leaves` 和 `leaf`；`no_outerwear` 加 `leaf_clothes` 一个都不留。没有衣服排在前面：里面有 `unclothed` 时，每个 `ask_wear` 都被拒，带不带款式都一样 |
| 服装管家的 `[世界规则]` | 写上每个成员的那一行，按卡上的顺序用 `；` 连接；没有那一行的成员不添东西；nature 大类的那一行不管里面有几个它的成员都只写一次，写在第一个的位置 |
| `hygienic` | 里面有 `outbreak` 时，不写的键读作 `true` |
| `loves_money` | 里面有 `boom_years` 时读作 `true`，除非卡上写了 `false` |
| `alcoholic` | 里面有 `drinkers` 时，不写的键读作 `true` |
| `sex_addict` | 里面有 `eros_first` 时，不写的键读作 `true` |
| `risky`、`loves_stealing` | 里面有 `crime_city` 时，`neutral` 或不写的 `risky` 读作 `love`，`loves_stealing` 读作 `true`，除非卡上写了 `false` |
| `loyal` | 里面有 `jianghu` 时读作 `true`，除非卡上写了 `false` |
| `naturism` | 里面有 `battle_maidens` 或 `body_cult` 时，喜好那一掷把 `neutral` 或不写的键读作 `love`。没有衣服排在前面：里面同时有 `unclothed` 时，不掷天然组的喜好 |
| 并肩作战或切磋 | 里面有 `battle_maidens` 时撕破她的衣服（见[美斗士的世界](#美斗士的世界)）；同时有 `unclothed` 时什么都不撕破 |
| 权重 | 里面有那个世界就成立：有 `always_raining` 时 `raining` 权重 3 倍、`snowing` 从不被抽到；有 `artists` 时 `flash_of_inspiration` 和 `creating` 权重 3 倍；有 `no_contraception` 时 `pregnancy_scare` 权重 3 倍 |
| `sex_together` | 里面有 `no_contraception` 时按戴套收下（见[世界规则](#世界规则)） |
| nature 大类的两个效果 | 里面有一个 nature 大类的地点或前提 `nature` 就成立，排在哪个位置都一样，叠在哪个地点上都一样：`["medieval", "nature"]` 是中世纪的农村，有 `medieval` 的清单、那句话和那一行 |
| `[角色]` 一行 | 在一个 `世界：` 后面按卡上的顺序列出每个成员，用 ` + ` 连接：`世界：酒池肉林的商朝 + 没有衣服存在的纪元` |
| 大类 | 没有：大类只用来写单个世界的清单 |

数组的顺序决定超出上限时丢掉哪几个成员，此外只影响 `[角色]` 一行和服装管家的 `[世界规则]`，不影响别的。

| `setting` | 她有什么 |
|---|---|
| `["shang", "unclothed"]` | `shang` 的种类（`on_the_road`、`on_a_carriage`、`fighting_together`、`watching_show`、`showering`），`modern` 的一个都没有：没有飞机，没有自拍。没有衣服，两种顺序都一样 |
| `["fantasy", "modern"]` | 两份清单都有：有飞机，也有徒步赶路，`fight_together` 和 `cycle_together` 都可能被答应 |
| `["communist_utopia", "modern"]` | `modern` 的清单，购物和警察都在内 |
| `["paleolithic", "dream"]` | 每个绑定世界的种类，因为 `dream` 全都有 |
| `["artists", "eternal_night"]` | `modern` 的清单：里面没有地点。两个创作种类权重 3 倍 |
| `["fantasy", "eternal_night"]` | `fantasy` 的清单：前提不添自行车 |
| `["modern", "no_toilets"]` | `modern` 的清单，没有厕所 |
| `["paleolithic", "nature", "no_toilets"]` | `paleolithic` 的清单，nature 大类的那句话和那一行，没有厕所 |
| `["ancient", "philosophers"]` | `ancient` 的清单：里面没有地点 |
| `["modern", "crime_city"]` | `modern` 的清单，再加 `fighting_together`；中性的 `risky` 读作 `love`，不写的 `loves_stealing` 读作 `true` |
| `["ancient", "jianghu"]` | `ancient` 的清单，再加 `fighting_together`；不写的 `loyal` 读作 `true` |
| `["modern", "battle_maidens"]` | 两份清单都有；中性的 `naturism` 读作 `love`，并肩作战或切磋撕破她的衣服 |
| `["ancient", "no_firearms", "always_raining"]` | `ancient` 的清单；递来的 `gun` 被拒，`raining` 权重 3 倍，从不下雪 |
| `["wartime_spy", "atlantis"]` | 两份清单都有，只少 `fighting_together`：不能并肩作战，`knife` 和 `gun` 也送不出去 |
| `["seaside", "no_outerwear"]` | `seaside` 的清单；回复 prompt 里有 nature 大类的那句话，`[世界规则]` 里两行都有，`ask_wear` 只剩六个款式 |
| `["atlantis", "undersea"]` | `atlantis` 的清单：不能并肩作战，`knife` 和 `gun` 也送不出去；没有天气，也没有海可看 |

**每个读它的地方。** 读她的世界的每个地方，读的都是全部成员：抽取和它的权重、判官之前的拒绝和它的零代价、`sex_together` 怎么收下、她的穿着、厕所的门槛、天气的门槛、各个键的读法、并肩作战、天然组的喜好、
撕破的那一行、服装管家的 `[世界规则]`、nature 大类的那句话和 `[角色]` 一行，1:1 回合、群聊发言人的回合和她主动发的消息都一样。这些文档里写「在 `unclothed` 里」或这样点名另一个世界的地方，
对写了多个世界的卡读作「她的世界里有 `unclothed`」；写「她的世界没有对应事件」的地方，读作「她的几个世界照上面合并之后没有它」。

### 想出门与想回家

两种会讲出来的插曲，把她的 `outing` 需求带进这一天：

| 种类 | 标签 | 类别 | 权重 | 冷却 | 持续 | 提示 |
|---|---|---|---|---|---|---|
| `want_to_go_out` | 想出门 | `mid` | 1 | 24 小时 | 1 到 3 小时 | `（你现在很想出门走走。）` |
| `want_to_go_home` | 想回家 | `mid` | 1 | 24 小时 | 1 到 3 小时 | `（你现在很想回家。）` |

她不离线，照常回复。没有门槛，在任何背景里都抽，住院也在内；和其他插曲一样，提示以背景的状态开头：
`（你正在住院。你现在很想出门走走。）`。两者都是[中景](#中景)种类：没有背景在进行时，后来的事占前景，这个念头在后面留着，
用户这时约她散步，散步不会把「想出门」顶掉。两者都和其他 `mid` 种类一样可以写进 `prefer_events`。`high` 的 `outing` 让
`want_to_go_out` 权重乘 3，`low` 的让 `want_to_go_home` 乘 3；`high` 的 `indulgence` 让 `want_to_go_out` 乘 2
（见[下文](#1-需求给种类加权)）。开始时，`want_to_go_out` 抬高 `outing`，`want_to_go_home` 压低它
（见[事件改动她的状态](#2-事件改动她的状态)）。

### 与 `/open` 的关系

事件消息算作会话里有人说过话，所以同一个当地日期里，生日和节日开场白都不会跟在它后面。事件消息落库时，
正在生成的开场白让路并返回 `null`；事件不会给开场白让路。开场白带 `正在经历` 和 `刚才` 两行，不带需求行；
离线类种类或约会进行期间 `/open` 返回 `null`。演过的[一拍](#事件的剧本)同样算作有人说过话。

### 存储

- `engine.persona_events` 每个事件一行：`instance_id`（随实例级联删除）、`session_id`（在哪个 session 抽到并讲出来；
  session 没了就置为 NULL）、`event_key`（在 session 内唯一）、`kind`、`started_at`、`ends_at`，以及 `message_id`
  （讲述它的那条消息；用户的动作写下的任何一起做的动作的种类，则是发出请求的那条用户消息；她不讲的离线类种类和她自己的请求写下的一起做的种类为 NULL，消息没了也置为 NULL）。类别和是否背景由种类推出，不存。
  种类是当前构建不认识的行，读取时跳过。第一次之后的经期没有行（见[她的周期](#她的周期)）；一个部分索引
  `persona_events_cycle_idx` 用来找实例最新的 `period` 和 `period_scare` 行，不论多久以前。
- 消息是 `engine.chat_messages` 的一行，带 `metadata.proactive = 'event'`；事件的种类和时间在 `persona_events` 里。
- `engine.persona_event_scripts` 每个事件最多一行，以 `event_id` 为主键：写成了就有 `premise` 和 `beats`，失败了两者都没有。
  `engine.persona_event_beats` 每演过一拍一行，带演它的那条消息；事件演到哪了，就是这些行的条数。消息被删掉的那一拍仍算演过。两张表都随事件删除。
- 她的状态存在每个存过它的回合的那行用户消息上，键为 `metadata.needs`：一份快照，带 `v: 2`、十个数值（`base`）和它们底下的十个心境（`mood`）、
  最近的标签和各自的时间（`labels`）、`fear_*` 标签在当前这一串里已经加了多少（`fear_run`）、这一回合是否以她说话收尾（`replied`）、
  回复把每项需求说过几次（`voiced`），以及她上一次被消息吵醒的时刻（`woke_at`）。水平不存。一个部分索引（`chat_messages_needs_idx`）让读取最新状态
  对每个 session 都是一次索引探测。读取时跳过 `v` 不认识的快照，用它认得的最新一份。没有 `v`、只以水平存着四项需求的值，
  读作这样一份状态：每项需求在它那一档的中间（0.25、0.50、0.75），其余各项都在静息处。
- 存量的 `taking_space` 和 `fell_out` 和其他事件一样是 `persona_events` 的一行，`message_id` 为 NULL；写下它们的那次选择在
  `engine.life_choices` 里（见[选择存在哪](#选择存在哪)）。

### 聊天之外

开启 [World Stories](world-system.zh.md#world-stories人生故事) 时，故事导演直接读该实例的事件，每件带标签、相对时间和她讲述时的那条
消息，另外还读在途背景、这一对的关系状态和冷战，以及这对关系里的 `confess`、`partner_up`、`propose`、`break_up` 选择（还有存量的 `ask_for_space`）和结果，
并把它们当作既成事实。约会、每个天然组种类（一起洗澡、一起淋浴、`free_diving_together`、`naked_horse_riding_together`、`naked_yoga_together`、`naked_hiking_together`、`naked_hot_spring_together`、`naked_dancing_together`、`naked_massaging_together`、`naked_catching_fish_together`）、每个激情组种类（`having_sex_together`、`body_washing_together`、`hot_tub_together`），以及 `using_toilet_together`、`asleep_together` 和 `custom_together` 不在其中：
和她同睡、洗澡、旅行请求的结果一样，它们只留在对话里。她主动发的消息不进它的聊天证据，所以一件事
不会被读成她对一句不相干的话的回答。World Memories 导演对名单里的每个角色读在途背景，不论开没开 stories，住院中的角色
就不会被写进聚会。两位导演都只读事件行：她的第一次月经和任何事件一样会被读到，[她的周期](#她的周期)推导出的经期不会，
`period` 行也从不是它们读到的在途背景。两位导演都不写事件，也不改上面的角色设置。需求不进其中任何一个。
两位导演的 payload 里还带着她的卡写的世界，即 `world` 字段（见[世界系统](world-system.zh.md#世界观worldview)）。

## 两者如何互相影响

下面的需求系数都是第二段里的系数；其余几个（[关联系数](#关联系数)、`prefer_events`、`is_virgin`、`homesick`、`sex_addict`、`hygienic`、`employed`、`outdoorsy`、`moody`、`reading`、`narcissistic`、`fear_heat`、`sea_activities`、`water`、`tv`、`radio`、`loves_stealing`、`sentimental`）
都不读需求。

### 1. 需求给种类加权

需求系数在抽取的第二段，对一个种类在它所属类别内的权重做缩放。它只决定类别里*哪一种*出现，不决定某个类别出不出现。
系数来自 `crates/eros-engine-core/src/events.rs` 里的 `needs_factor` 和 `indulgence_factor`：

| 需求水平 | 种类 | 系数 |
|---|---|---|
| `emotional` 为 `high` | `ex_message` | ×3 |
| `emotional` 为 `high` | `animal_encounter`、`want_quarrel`、`want_quarrel_stranger`、`want_quarrel_superior`、`want_quarrel_client` | ×2 |
| `outing` 为 `high` | `want_to_go_out` | ×3 |
| `outing` 为 `high` | `want_to_see_sea` | ×2 |
| `outing` 为 `low` | `want_to_go_home` | ×3 |
| `indulgence` 为 `high` | `want_to_go_out` | ×2 |
| `indulgence` 为 `high` | `drinking`、`smoking`、`smoking_weed` | ×3 |

`indulgence` 那两行是单独的一个系数，和上面各行相乘：`outing` 与 `indulgence` 都为 `high` 时 `want_to_go_out` 为 ×6。
`social` 和六项情绪不给任何种类加权。只有部署配置了判官、并且角色有存下的状态时，系数才生效（状态推到调用时刻）；否则所有系数都是 1。
系数不是门槛：权重 ×3 的种类仍然要先有资格。

### 2. 事件改动她的状态

事件在开始时按它的种类改动一次她的状态。不为它写任何东西：读取时，把该实例在存下状态之后开始的每个事件，
各在它的 `started_at` 推算进去（见[回合之间的时间](#回合之间的时间)）。增量是名义值（见[谁来改动它](#谁来改动它)），
来自 `crates/eros-engine-core/src/needs.rs` 里的 `event_deltas`：

| 种类 | 增量 |
|---|---|
| `want_quarrel`、`want_quarrel_stranger`、`want_quarrel_superior`、`want_quarrel_client`、`scolded_by_stranger`、`scolded_by_superior`、`scolded_by_client` | `irritability` +0.20、`dejection` +0.10 |
| `got_hit_by_stranger`、`got_hit_by_superior`、`got_hit_by_client` | `irritability` +0.20、`dejection` +0.10、`fear` +0.15 |
| `ex_message`、`ex_wants_back` | `anxiety` +0.12、`emotional` +0.15 |
| `unwell`、`sick`、`hospitalized`、`post_surgery` | `dejection` +0.12、`emotional` +0.15 |
| `period_scare`、`pregnancy_scare` | `fear` +0.25、`anxiety` +0.20 |
| `got_lost`、`missed_ride` | `anxiety` +0.10、`irritability` +0.10 |
| `want_to_quit_job`、`pondering_life` | `dejection` +0.10 |
| `want_to_go_out` | `outing` +0.25 |
| `want_to_go_home` | `outing` −0.25 |
| `bros_gathering`、`sis_gathering` | `social` −0.20、`elation` +0.10 |
| `flash_of_inspiration` | `elation` +0.20 |
| `on_a_date`、`traveling_together` | `outing` −0.25、`social` −0.15、`emotional` −0.10、`elation` +0.20 |
| `having_sex_together` | `emotional` −0.15、`anxiety` −0.10、`elation` +0.20；由她[不戴套的请求](#她不戴套的请求)或为了[出气](#出气)的请求写下的，再加 `play` +0.20 |
| `asleep_together` | `emotional` −0.15、`anxiety` −0.10 |
| 户外组的一起做的种类（见[一起做的动作的分组](#一起做的动作的分组)），包括 `barbecuing_together` | `outing` −0.25、`social` −0.10、`elation` +0.10 |
| 算作给了一样东西的一起做的种类：`smoking_together`、`smoking_weed_together`、`drinking_together`、`eating_hotpot_together`、`eating_together`、`cooking_together`、`eating_seafood_together`、`formal_dinner_together`、`drinking_milk_tea_together` | 那次 give 的那一行（见 [give 会改动需求](#give-会改动需求)），再加 `social` −0.10 |
| 其他任何一起做的种类 | `social` −0.10 |
| 其他任何种类 | 不改动 |

一个种类从上往下读，取它符合的第一行。一起做的种类不论是谁提的都改动她的状态：用户被接受的一起做的动作、被接受的约会，
和用户对她自己的请求说的“好”，写下的是同样的行。`having_sex_together` 那一行多出的 `play`，看的是写下这个事件的那次请求；
用户自己不戴套的 `sex_together`，这一份来自动作（见 [give 会改动需求](#give-会改动需求)）。

判官照样读 `[近期事件]` 一行，以及 give 带来的 `[用户动作]` 和之后的 `[身体状态]`，用在它要决定的所有事情上；这里的东西它一样都不评。

### 3. 离线的那一段不存状态

被离线类种类压成沉默的回合不跑判官，所以什么都不存，它的消息也不算输入：没有标签，没有接触，也不结束对回复的等待。
这一段里，推算一直从最后存下的状态往前走，这一段之后第一个存状态的回合读到的就是推算的结果：
一段很长的沉默之后，她读起来比之前更想找人说话。

合在一起，两者构成一个回路：想出门的角色更可能抽到 `want_to_go_out`；这件事开始时抬高 `outing`；
和用户一起出门，不论是约会还是户外组的一起做的动作，再把它压下来。

## 生活选择

**生活选择**是她向用户提出的一个真实请求，有些回答有真实的代价。它由上面那套机制搭起来：她的请求是一条主动消息，被接受的请求可能写入一个事件，
用户的回答走一个端点。一共十三种：

| 种类 | 她问用户 | 规则 |
|---|---|---|
| `confess` | 愿不愿意和她在一起 | [浪漫选择](#浪漫选择) |
| `partner_up` | 愿不愿意和她结成伙伴 | [浪漫选择](#浪漫选择) |
| `propose` | 愿不愿意嫁给她、娶她 | [浪漫选择](#浪漫选择) |
| `break_up` | 分手 | [浪漫选择](#浪漫选择) |
| `sleep_together` | 愿不愿意和她上床 | [浪漫选择](#浪漫选择) |
| `fall_asleep_together` | 愿不愿意躺在一起睡觉，仅此而已 | [浪漫选择](#浪漫选择) |
| `travel_together` | 一起去旅行 | [一起去旅行](#一起去旅行) |
| `bathe_together` | 一起洗澡 | [一起洗澡](#一起洗澡) |
| `body_wash_together` | 她的 `bathe_together` 开始的淋浴期间，用自己的身体帮彼此搓洗 | [她提议更进一步](#她提议更进一步) |
| `hot_tub_together` | 她的 `bathe_together` 开始的泡澡期间，一起换到按摩浴缸里 | [她提议更进一步](#她提议更进一步) |
| `formal_dinner` | 一起去吃正式大餐 | [一起吃饭或吃正式大餐](#一起吃饭或吃正式大餐) |
| `eat_together` | 一起吃顿饭 | [一起吃饭或吃正式大餐](#一起吃饭或吃正式大餐) |
| `bail_out` | 愿不愿意保释她 | [被捕](#被捕) |

挪动这一对[关系状态](affinity-model.zh.md#关系状态)的，只有前四种。不论处在什么状态，这一对都可能陷入[冷战](#冷战)，冷战不是谁提出来的。

### 她什么时候提出

engine 在每一轮 affinity 评估已经落库的 1:1 文字回合结束时检查（即*被判官评过的回合*：affinity 评估器跑过、verdict 落了库，
不管部署有没有配置 PDE 判官），时间在落库之后，也在给这一回合打完[标签](#用户消息的标签)之后，所以她的请求读到的是这一回合留给她的状态；打标签花多久，请求就晚多久。它先让[冷战](#冷战)开始或结束，再按这个顺序检查各种类：`bail_out`、`break_up`、为了[出气](#出气)约上床、`confess`、`partner_up`，
然后是 `propose` 或她的同睡请求，然后 `bathe_together`，然后是她提议更进一步（`body_wash_together` 或 `hot_tub_together`），然后 `formal_dinner`，然后 `travel_together`，最后 `eat_together`。每种都有自己的触发条件，读的是已落库、做过时间衰减的状态；
每种还都要满足下面几条，“新的连续”那条另有例外：

- **新的连续。** 只有该 session *连续起算点*之后的、被判官评过的回合才计数。起算点取它最新一次选择的 `asked_at` 和 `resolved_at`
  （已存的、被接受的 `ask_for_space` 取它那段分开的结束时刻）以及它最新一行 `relationship` 事件中最晚的那个；状态或冷战每变一次都会写这样一行。
  她等到了回答的那段等待期间发生的、被判官评过的动作回合属于那段经过，不计数；过期的请求以 `asked_at` 为锚，所以它等待期间的动作回合照样计数。
  转换了不理会的请求的那一轮，是新连续的第一轮。提出一次就用掉这段连续：下一次要新的被判官评过的回合。
  有四种不数被判官评过的回合：`bail_out`，触发是一次警察事件（见[被捕](#被捕)）；`bathe_together`，触发是一起上床（见[一起洗澡](#一起洗澡)）；
  `body_wash_together` 和 `hot_tub_together`，触发是正在进行的淋浴或泡澡（见[她提议更进一步](#她提议更进一步)）。为了[出气](#出气)提的 `sleep_together` 也不数。
- **跑道清空。** 角色的所有 session 都没有待回答的选择，角色也没有正在进行的[约会](activities.zh.md)、存量的分开（`taking_space`）和 `taken_away`。她只有一段人生，所以同一时间最多只有一个请求待回答：
  一种请求提出之后，同一轮后面的检查都会发现跑道已经占住。约会自己的回合从来不是被判官评过的回合，所以从不触发选择。
- **合适的 session。** 角色是 genome 角色的 1:1 文字 session。语音 session 不会触发、送达或结算选择，群聊根本不写好感度，
  BYOC session 从不触发，因为结算端点不服务 BYOC。

触发是 engine 对已落库状态做的数学，没有判官被问到她该不该提出。

**她手上的工作。** 有背景在进行、前景是 `temp_work` 时，被接受后会写入与用户一起的事件的七种请求都等着（见[中景](#中景)）：
`sleep_together`、`fall_asleep_together`、`bathe_together`、`body_wash_together`、`hot_tub_together`、`eat_together` 和 `formal_dinner`。
什么都不记为已定，冷却也不开始；其余六种照常检查。

**她想要什么。** 有六种还要等她的状态（见[需求](#需求)）：她想要那件事的时候才提出。每一条都在这种请求的其他条件之后、
跑道之前检查：

| 种类 | 她想要的条件 |
|---|---|
| `eat_together` | `social` 为 `high`，或卡上 `gluttony` 或 `cooking` 为 `true` 且 `indulgence` 为 `high` |
| `formal_dinner` | `elation` 为 `high` |
| `travel_together` | `outing` 为 `high` |
| `sleep_together`（为了[出气](#出气)提的除外）、`fall_asleep_together` | `play` 或 `elation` 为 `high` |
| `bathe_together` | `elation` 为 `mid` 或 `high`，且 `anxiety`、`dejection`、`irritability`、`fear` 没有一项为 `mid` 或 `high` |

`anxiety`、`dejection`、`irritability` 或 `fear` 为 `high` 时，前五种都不提出。`bail_out`、`break_up`、`confess`、
`partner_up`、`propose`、`body_wash_together` 和 `hot_tub_together` 不读状态。

- **读哪一份状态。** 除 `social` 以外的每一项，读这一回合留下的状态：这一回合自己那行用户消息或更早的、最新存下的状态，
  推到检查的时刻，所以这一回合做的事算数（这一回合她接受的一份吃的已经缓解了 `indulgence`）。`social` 读的是这一串消息的
  第一条到来时她的样子：这一回合的消息所在的那一串（用户在她任何一个 session 里发给她的消息，每条距上一条不到 30 分钟，
  往前找 12 小时）里第一条消息之前、最新存下的状态，推到那条消息的 `sent_at`。消息本身就是让 `social` 降下来的陪伴，
  到这一回合结束时，它回应过的那份想要已经看不出来了。
- **什么时候读。** 每次检查读一次：第一个过了自己其他条件的触发要它时才读，同一次检查里后面的触发沿用。
  没有任何触发走到这一步的检查什么都不读。
- **没有 PDE 判官**就没有状态：凡是读她状态的条件都算满足。她的时钟、她的就寝时间和一起洗澡对一起上床的那些条件照样适用，
  所以这样的部署六种都留着。
- **有 PDE 判官但读不到状态**（这一回合那行或更早没有存下的状态，这一串第一条消息之前没有，或读取失败）：读她状态的条件
  一条都不满足，这一回合六种都不提出。所以角色最初的那一串消息里，这六种一种都不会提出。

被吵醒的回合（见[睡眠](#睡眠)）里，冷战和其他回合一样照常开始或结束，而请求只检查一种：为了[出气](#出气)约上床。

### 她的请求与送达

触发之后，依次发生：

1. **她的话。** companion 对话模型走和事件消息相同的主动消息路径生成这个请求（角色设定、历史窗口、记忆召回、`[now]`；
   没有判官，不流式，没有用户消息行），用这一对的回复记录下来的 scope，也就是她平时回复读的那一份；没有记录的一对按浪漫相容处理。舞台提示是最后一条 `user` 消息，不落库；每种的舞台提示见
   [model-config.zh.md](model-config.zh.md#taskspde_decision--opt-in-llm-pde-判断器)。这条消息是一行普通的 assistant 消息，
   `assistant_action_type = 'proactive'`、`metadata.proactive = 'life_choice'`，在调用已读接口之前一直是未读，不跑 post-process。
2. **选择这一行。** `engine.life_choices` 里的一行，和她的消息在同一个事务里写入：种类、状态 `pending`，`asked_at` 就是这条消息的 `sent_at`。
   待回答的窗口是 24 小时；过期时刻是 `asked_at` 加 24 小时，推算出来，不存。角色已经有一个待回答的选择，或者连续起算点在触发读取之后挪动了，
   这次写入就让步。

回复为空、被规则剥到一无所剩，或生成失败，什么都不写：没有消息，没有选择行，之后符合条件的回合还可以再问。这个检查在这一轮
post-process 里排在好感度落库、feeling 摘要和打标签之后，所以它的生成不会拖慢这几件事，这一轮自己的好感度写入（状态加事件行，一个事务）
也不受影响。这一对记录下来的 scope 只决定有没有资格，别的什么都不决定；她在结算时的回复，用结算请求自己带的 scope。

选择待回答且未过期期间，events 路由对这个角色什么都不抽。她提出时已经在进行的插曲或冷却期照样跑到回答出来为止；写入事件的接受，被接受的
`confess`、`partner_up`、`propose` 或 `bail_out`，以及写入 `taken_away` 的、被拒绝的 `bail_out`，都会把它截断，[中景](#中景)事件按它自己的规则除外。

**送达。** 通知搭在逐轮的好感度 delta 查询上，即
[`GET /bff/v1/comp/affinity/{session_id}/event`](api-reference.zh.md#get-bffv1compaffinitysession_idevent)。
它的 `event` 对象多一个可选字段 `life_choice`（`id`、`kind`、`options`、`asked_at`、`expires_at`、`message_id`），
在响应时按该 session 待回答、未过期的选择现场拼出，没有时不带。请求落在触发那一轮的事件落库之后几秒，所以这一轮自己放行的那次查询
通常赶不上它：适配过的客户端在历史里某一行带 `occasion: "life_choice"` 时，应当重新拉一次 delta。两个历史路由
（[canonical](api-reference.zh.md#get-compchatsession_idhistorylimit20offset0) 与
[BFF](api-reference.zh.md#get-bffv1compchatsession_idhistorylimit50offset0)）都把主动 assistant 行的 `metadata.proactive`
作为可选的 `occasion` 给出，其他行省略。她那条请求所在的行，在两个历史路由和 BFF start 打包里还带一个 `life_choice` 回执
（`id`、`kind`、`status`、`resolved_at`），重新加载也能看出这次选择怎么收场。
回答带来的降档和状态挪动都不会从这条路由返回，客户端不会遇到不认识的 `event_type`；新的状态在结算响应里带回，别的设备从绝对值路由读。

**降级本身就是设计。** 没有适配的下游会忽略这个不认识的字段，把请求当成一条普通的主动消息渲染，用户用文字回复。
这就是下面的"不理会"那条路。什么都不会坏；选择的界面完全是增量。

### 用户的回答

回答是 `POST /v2/comp/session/{session_id}/life-choices/{choice_id}`，带 `{"response": "accept" | "decline"}`
（[接口参考](api-reference.zh.md#post-v2compsessionsession_idlife-choiceschoice_id)），也可以是用户自己的话，或者沉默：

| 路径 | 怎么发生 | 选择的状态 | 代价 |
|---|---|---|---|
| 接受 | 端点，`accept` | `accepted` | 无，只有 `break_up` 例外：它让 chemistry 落进第 −1 档；开始什么、挪动什么，看种类 |
| 拒绝 | 端点，`decline` | `declined` | 有些种类降档，为了[出气](#出气)提的 `sleep_together` 不降；被拒绝的 `bail_out` 不降档，写入 `taken_away` |
| 不理会 | 待回答期间用户的第一条普通消息 | `ignored` | 无，也没有事件 |
| 过期 | 24 小时内既没回答也没发消息 | 仍为 `pending`，读作已过期 | 无 |

**接受与拒绝。** 一个事务回答这次选择并付清代价：接受写入的事件（`bail_out` 是拒绝写入的）、挪动的状态、拒绝降的线，以及被接受的分手的代价。各种类做什么，见各自的小节。
然后她用一条主动消息回应，`metadata.proactive = 'life_choice'`，用请求自己的 scope 生成并返回；回复生成失败或为空，回答和它做的一切照样保留。
降档产生的好感度事件和它的 context 键见 [affinity-model.zh.md](affinity-model.zh.md#生活选择的降档与冷战减半)。

**状态变了。** 动作轮次不会结算她待回答的请求，所以请求等着的时候，关系状态可能已经变了：她的 `propose` 还在等，用户自己的 `break_up` 被接受了。
`confess`、`partner_up`、`propose` 或 `break_up` 的回答到达时，如果状态已经不是这种请求会从中提出的状态，就返回 `409`，什么都不写；
请求自己过期。只看状态：冷战里提出的 `break_up`，冷战结束之后照样可以回答。

**不理会。** 选择待回答期间到达的第一条普通用户文字消息就是回答：状态变为 `ignored`，不论哪种，都没有代价，也没有事件。
不改任何档位；判官像读任何一轮那样读用户写的话，自己给这一轮打分。时钟看的是用户那一行的 `sent_at`：
只有在她提出之后发出的消息才会触发（提出时已经在路上的那条不算回答），排队或被重新驱动的回合读到的结果相同。
**动作轮次**（give、打赏、亲吻）不算回答：它按自己的规则回复，请求仍然待回答，因为她等着的时候收到礼物，是在示好，不是在回答。
`/open` 开场白和 reaction 都不会让它结算。

**过期。** 24 小时内既没有回答、也没有消息，选择就此失效。它在表里的状态仍是 `pending`，但处处读作已过期：delta 上的字段不再附带，
端点返回 `409`，之后的消息什么都不转换。没有任何代价；之后再提出，需要重新满足它完整的触发条件。

结算和一条进来的用户消息按事务竞争。先写入的赢，输的一方什么都不写（端点返回 `409`）。

端点可以改用 server-sent event 流回答：先发一帧 `resolved`，带已提交的回答和新的好感度，再边生成边给她的回话。见
[API 参考](api-reference.zh.md#openeventslife-choices-的流式响应)。

### 冷战

用户把她的耐心磨光了，这一对就陷入**冷战**。冷战是 session 好感度行上的一个标记，叠在这一对的任何状态之上；冷战结束，底下的状态原样露出来
（见 [affinity-model.zh.md](affinity-model.zh.md#冷战)）。冷战不是谁提出来的。

**什么时候开始。** 每个被判官评过的 1:1 文字回合之后、检查她的请求之前，engine 读起算点之后各个被判官评过的回合里判官给的耐心档
（`patience_grade`，1 到 3，读自每个回合的 `state_after`），从新到旧。最新三个全是最低档 1，或最新七个里至少五个是，冷战就开始。
分手被拒绝时也开始，不论是她提的还是用户提的，已经在冷战时除外。不读档位差距、相容与否或关系状态。

读的是判官自己的档，不是推算出的 `patience`：后者是档位乘上 bond 线的加成，bond 低时就算最高档也到不了 0.5，拿它设门槛，可能把一段新关系永远困在冷战里。
`state_after` 里没有这个档的回合，读作中间档 2。

**什么时候结束。** 起算点之后最新三个被判官评过的回合，耐心档全都高于最低档（`avoidant` 为 `true` 的角色是四个，为 `false` 的是两个；见[她的依恋类型](#她的依恋类型)），或者分手被接受。冷战的每一次开始和结束都写一行 `relationship` 事件，
它会挪动连续起算点：让冷战开始的那几轮不算进让它结束的连续里，冷战结束也让每一种请求重新开始计连续。

**她会说出来。** 由连续触发的冷战开始时，她通过和请求相同的路径发一条主动消息，用 engine 默认的 scope，不带选择行：`metadata.proactive = 'cold_war'`
（历史路由里的 `occasion`），舞台提示是

```
（你对对方的耐心被磨光了。你决定不再给对方好脸色，告诉对方你现在不想好好说话。）
```

标记先落库：消息生成失败或为空，冷战照样开着，她什么都不说。分手被拒绝而开始的冷战没有单独的消息，她的拒绝就是那一轮的回复；冷战结束也不写消息。

**冷战期间。**

- 她照常回复，只是冷淡：回复的 `[relationship]` 段落最后一行是 `你们正在冷战`，判官读到 `冷战中=是`。
- 四个线轴上每一个为正的已提交增量一律减半，窗口收口、被拒动作的结论和约会结算都是如此
  （见 [affinity-model.zh.md](affinity-model.zh.md#生活选择的降档与冷战减半)）。冷战开始时什么都不降。
- 她不提任何暖向的请求：没有 `confess`、`partner_up`、`propose`、暖向的 `sleep_together`、`fall_asleep_together`、`bathe_together`、`body_wash_together`、`hot_tub_together`、`travel_together`、`formal_dinner` 或 `eat_together`。
- 处在可分手的状态时，她可以提出分手（见[下文](#浪漫选择)）。
- 她可以为了[出气](#出气)约上床，只是冷战开始的那一回合不行。

待回答的选择或进行中的约会，既挡不住冷战开始，也挡不住它结束。只有 genome 角色的 1:1 文字 session 才有冷战；BYOC session 始终是 `none`，没有冷战。

### 浪漫选择

有六种选择跟着这段关系本身走。四种挪动关系状态：`confess`，她告白，问用户愿不愿意和她在一起；`partner_up`，她提出和用户结成伙伴；`propose`；以及 `break_up`。
另外两种是她想和用户过夜的请求：`sleep_together`，指上床；`fall_asleep_together`，只是躺在一起睡觉。她问哪一种，由这一对的关系状态决定。
`sleep_together` 还有两种形式，各有一节：[不戴套的](#她不戴套的请求)，这里的每条规则都适用，另外还要更多条件；为了[出气](#出气)的，不读关系状态，
这一节的规则里只共用这一对的相容、她的经期，以及在水里和在床上那几条。

**谁有资格。** `confess`、`propose`、`sleep_together` 和 `fall_asleep_together` 只问调用方通过它发来的 `affinity_scope` 标明为浪漫上相容的一对
（判据见[接口参考](api-reference.zh.md#post-v2compsessionsession_idlife-choiceschoice_id)）。不满足这条判据、或没有记录到 scope 的一对，永远不会被问到这几种。
`partner_up` 和 `break_up` 不读 scope：chemistry 领先的不相容一对什么都不会被问到，等 bond 追上来，她会提出结成伙伴。已经到达的状态，不会因为 scope 变了而撤回。
engine 不接收性别或性取向，也不判断谁会被谁吸引。

**从哪些状态提出。**

| 种类 | 从这些状态提出 |
|---|---|
| `confess` | `none`、`ex`、`partner`、`peer` |
| `partner_up` | `none`、`ex`、`peer` |
| `propose` | `dating`、`fwb`、`situationship` |
| `break_up` | 冷战期间的可分手状态（`dating`、`partner`、`fwb`、`situationship`、`engaged`） |
| `sleep_together` | `dating`、`engaged`、`fwb`、`situationship`，以及 chemistry 在第 4 档或以上的 `partner` |
| `fall_asleep_together` | `none`、`peer`、`ex`，以及 chemistry 在第 3 档的 `partner` |

所以 `dating`、`engaged`、`fwb` 和 `situationship` 即使之后 bond 超过了 chemistry，也不会被提出结成伙伴；`engaged` 既不会被告白，也不会被求婚。

**她什么时候提出。** 检查和每种选择在同一个位置，读同样已落库、做过时间衰减的状态，跑道和 session 的条件也相同；冷战期间暖向的几种都不检查。
*领先*的线是档位较高的那条；档位相同时看分数，分数完全相同算 bond 领先。一个被判官评过的回合，在推算出的 `warmth` 和 `patience` 都高于 0.7 时算*温暖*，
值读自该回合的 `state_after`；0.7 是 engine 自己的规则阈值，不是判官的档。

| 种类 | 档位 | 被判官评过的回合 | 等待 |
|---|---|---|---|
| `break_up` | 无 | 最新 3 个全在判官的最低耐心档 | 除新的连续外没有 |
| `confess` | chemistry 领先，在第 3 档或以上 | 最新 3 个的 `warmth` 都高于 0.7（按 [`avoidant`](#她的依恋类型) 为 5 或 2 个） | 从该 session 最近一次状态变化起 14 天，以及从 `confess` 上一次任何形式的回答起 14 天 |
| `partner_up` | bond 领先，在第 3 档或以上 | 最新 3 个的 `patience` 都高于 0.7（按 [`avoidant`](#她的依恋类型) 为 5 或 2 个） | 从该 session 最近一次状态变化起 14 天，以及从 `partner_up` 上一次任何形式的回答起 14 天 |
| `propose` | chemistry 和 bond 都在第 4 档或以上 | 最新 8 个里至少 5 个温暖（按 [`avoidant`](#她的依恋类型) 为 7 或 3 个） | 被接受或不理会的 `propose` 之后 14 天；被拒绝或过期之后，等新的连续 |
| `sleep_together`、`fall_asleep_together` | chemistry 在第 3 档或以上；[不戴套的](#她不戴套的请求)要 chemistry 第 4 档（`partner` 要第 5 档）和 bond 第 3 档 | 最新 3 个全都温暖 | 有了结果就不再提（见下） |

`confess` 只读 warmth，`partner_up` 只读 patience：warmth 受 chemistry 加成，patience 受 bond 加成，另一条线低于约 0.415 时温暖的回合根本出不来，
明显一头热的一对就永远不会被问到。*状态变化*指状态真的挪动了的 `relationship` 事件；冷战开始或结束不算。任何形式的回答指接受、拒绝或不理会；过期不算。
让冷战开始的那一轮会挪动连续起算点，所以 `break_up` 要在它之后再有三个最低档的回合。`propose` 与她的同睡请求同一轮都满足时，触发 `propose`。
她的经期里（见[她的周期](#她的周期)），回合之后她不提 `sleep_together`，也不拿 `fall_asleep_together` 顶替；这个请求等到经期过后的回合再提。为了出气的请求在经期里仍然可能提出，用来[代替突然很想要](#代替突然很想要)。
`propose`，以及状态对应的 `fall_asleep_together`，照常提出。这一对在水里或在床上时也一样，即正在进行的是在水里的种类的冷却期（见[一起做的动作的分组](#一起做的动作的分组)：
`swimming_together`、`scuba_diving_together`、`surfing_together`、`windsurfing_together`、`hot_spring_together`、`showering_together`、`bathing_together`、`body_washing_together`、`hot_tub_together`、`free_diving_together`、`naked_hot_spring_together`）
或 `having_sex_together`：她不提 `sleep_together`，这个请求等到它结束之后被判官评过的回合再提。

两种同睡请求还都要等她想要：`play` 或 `elation` 为 `high`，有负面情绪为 `high` 时都不提（见[她想要什么](#她什么时候提出)）。
`fall_asleep_together` 只在她卡上时钟的就寝时间前后一小时内提出：从她[睡眠](#睡眠)时段开始前一小时（含）到开始后一小时（不含），
也就是 00:00 到 02:00，`nightowl` 是 03:00 到 05:00。卡上没有合法 `timezone` 的角色从不提它，状态对应它的一对于是两种同睡请求都没有。
吵醒她的回合，以及它开头的那一串消息里后面的回合，这两种都不提（见[睡眠](#睡眠)），所以过了就寝时间，她只在一直没让她睡的那场对话里提。`propose` 既不读她的状态，也不读时钟。

四种挪动状态的请求，只要状态、等待和连续允许，就可以再提，所以分手之后这一对可以再走一遍，只是 chemistry 要重新爬上来：被接受的分手让它落进第 −1 档，而她的 `confess` 要它领先并且到第 3 档。她的同睡请求只提一次。
每种形式在一个 session 里有了*结果*，在那里就不再触发；带来结果的，是对她某次请求的回答，或者她在这个 session 或它的约会里答应过的、用户自己提的请求：

| 她的请求 | 她提过、被用户接受或不理会的这些请求让它有结果 | 用户提过、她答应了的这些请求让它有结果 |
|---|---|---|
| `fall_asleep_together` | `fall_asleep_together` | `fall_asleep_together` |
| `sleep_together`，普通的 | `sleep_together`，普通的或不戴套的 | `sex_together`；角色卡上 `is_virgin` 为 `true` 时没有 |
| `sleep_together`，不戴套的 | `sleep_together`，不戴套的 | 带 `protection: false` 的 `sex_together` |

所以普通的请求已经有了结果的一对，等足够亲近了，还可能被问一次不戴套的。为了出气的请求不给别的请求带来结果，自己也不受别的结果影响：它有[自己的间隔](#出气)。
被拒的不算结果；她已经提出、还在等回答的请求保持原样，照常被回答或过期。问过一起睡的一对，等状态够了，照样可能被问上床。

**用户的 `propose` 和 `break_up`。** 两者都不带字段，也不是一起做的动作：不写事件，本身也不是出图回合。在判官之前，状态不是 `dating`、`fwb`
或 `situationship` 时用户的 `propose` 被拒，状态不可分手时用户的 `break_up` 被拒；这样的拒绝什么都不发生，也不问判官。
其余由判官决定：`propose` 被接受，这一对成为 `engaged`；`break_up` 被接受，这一对成为 `ex`、冷战结束，chemistry 落进第 −1 档（见[下文](#分手的代价)），被拒绝则状态不变、没有冷战时开始冷战。
被拒都不降档。判官失败的回合和其他动作一样按接受处理，状态照样挪动。状态在保存回答的那个事务里挪动，落在这一轮的 session 上，约会里则落在发出邀约的那个 session 上。BYOC 实例上什么状态都不挪动：
用户的 `propose` 在任何状态下都交给判官，什么都不挪动；`break_up` 一律被拒。用户可以再提，每次都由判官决定。
部署的 [`tones.emotional`](model-config.zh.md#tones--聊天语气仅限-chat-任务) 大于 0 时，她对这两者的回复都用 `emotional` 语气，接受、拒绝都一样。

**她的请求。** 送达方式和每种请求一样（见[上文](#她的请求与送达)），没有档位差距。舞台提示见
[model-config.zh.md](model-config.zh.md#taskspde_decision--opt-in-llm-pde-判断器)。

**回答。** 同一个端点，同样的 `409` 规则，状态变了时同样返回 `409`（见[上文](#用户的回答)），同样的响应形状。

| 种类 | 接受 | 拒绝 |
|---|---|---|
| `confess` | `none` 或 `ex` 变为 `dating`，`partner` 变为 `fwb`，`peer` 变为 `situationship`；正在进行的插曲结束 | 状态不变；chemistry 降一档 |
| `partner_up` | 这一对变为 `partner`；正在进行的插曲结束 | 这一对变为 `peer`；什么都不降 |
| `propose` | 这一对变为 `engaged`；正在进行的插曲结束 | 状态不变；bond 和 chemistry 各降一档 |
| `break_up` | 这一对变为 `ex`，冷战结束，chemistry 落进第 −1 档（见[下文](#分手的代价)） | 状态不变，冷战继续（已经结束的话重新开始）；什么都不降 |
| `sleep_together` | 从此刻开始 30 分钟的 `having_sex_together`，作为 `event` 返回，和用户的 `sex_together` 被接受时一样；正在进行的插曲结束 | chemistry 降一档；为了[出气](#出气)提的不降 |
| `fall_asleep_together` | 从此刻开始一到四小时的 `asleep_together`，作为 `event` 返回，和用户的 `fall_asleep_together` 被接受时一样；她照常回复，正在进行的插曲结束 | chemistry 降一档 |

除 `break_up` 外，接受没有代价，背景照旧；只有 `sleep_together` 和 `fall_asleep_together` 返回 `event`。表里「正在进行的插曲结束」不包括让得开的[中景](#中景)事件；
`confess`、`partner_up` 和 `propose` 的接受也从不结束 `temp_work`。不理会和过期不论哪种都没有代价。
状态挪动和一行 `relationship` 事件在同一个事务里写入（见 [affinity-model.zh.md](affinity-model.zh.md#关系状态)）。
拒绝的降档，是被拒动作的落点规则作用在被点名的那几条线上，与结算在同一个事务里，这几条线的 `pending_deltas` 也清零。动作轮次不会结算它。

故事导演把这四种挪动状态的选择连同结果、以及这一对的关系状态和冷战，当作引擎记录的事实来读（见[聊天之外](#聊天之外)）；她同睡请求的结果只留在对话里。

#### 她不戴套的请求

更亲近一步的一对，她的 `sleep_together` 是不戴套的。它是同一个请求，由同一个触发提出，在普通请求的条件之外还要下面几条都成立：

- chemistry 在第 4 档或以上（`partner` 要第 5 档），bond 在第 3 档或以上；
- 角色卡的 `risky`，按她的世界读出来，不是 `dislike`；
- 角色卡上 `is_virgin` 为 `true` 时，她普通的 `sleep_together` 在角色的任何一个 session 里被接受过。为了出气的不算，用户自己的 `sex_together` 也不算；
- 在这个 session 里还没有结果（见[上文](#浪漫选择)）。

没有全部成立时，这次触发接着去看普通的请求。

**不告诉用户。** 请求用的是普通的舞台提示，所以她的话里没有暗示；没有哪个响应、回执或流帧带着这个区别，客户端照画任何一个 `sleep_together` 就行。
用户答应之后，从她的回应里才知道，那条回应的提示写明了：

| 她的世界 | 用户答应时，她回应的提示 |
|---|---|
| 任何世界 | `（对方答应了你的邀请，你们这次不戴套。）` |
| 任何世界，在[她的排卵日](#她的排卵日)里 | `（对方答应了你的邀请，你们这次不戴套，想来得粗暴、激烈一点。）` |
| 其中有 [`no_contraception`](#世界规则)，哪一天都一样 | `（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）` |

没有避孕措施的世界里，戴不戴套没有意义，同样条件下的同一个请求就变成了来得粗暴一点。她的世界和这一天都按用户回答的那一刻读。

**回答**的代价和写下的东西和普通请求一样：拒绝让 chemistry 降一档，用普通的提示；接受开始 `having_sex_together`，它对她状态的改动再加 `play` +0.20
（见[事件改动她的状态](#2-事件改动她的状态)）。用户答应时她的回应，是 [`erotic` 语气](#她想要你的时候)的时刻之一。

#### 出气

她心里不痛快时，可能会为了发泄约用户上床：在接口上是同一个 `sleep_together`，出于火气而不是温情，而且总是不戴套。只有她能开这个头，没有哪个用户动作可以请求它。它在回合之后提出，或者[代替突然很想要](#代替突然很想要)。

回合之后的那种，在每个被判官评过的 1:1 文字回合之后检查，排在 `break_up` 之后、`confess` 之前，下面几条都要满足：

- 有一个起因（见下），并且掷中了（概率见下）；
- 这一对在浪漫上相容，判法和其他浪漫选择相同；
- 她和用户之间超过 50 条消息，她和这个用户的所有 1:1 文字 session 合起来算。用户合成一轮来回答的几行算一条，一次回复的几行也算一条；产品帮助的行不算；
- 最近 3 天里，角色的任何 session 都没提过这种请求，不管那次的结果如何；
- 她不在经期里，没有在水里的种类的冷却期，也没有正在进行的 `having_sex_together`；
- 她的前景不是守着的 `temp_work`（见[中景](#中景)）；
- 每种请求都要的跑道清空和合适的 session（见[她什么时候提出](#她什么时候提出)）。

它不读关系状态；档位只在概率和被吵醒那个起因里读；不读温暖的回合、她想不想要，也不读角色卡的任何键。冷战挡不住它，只有冷战开始的那一回合例外：那一回合她只说这件事。

| 起因 | 什么时候成立 | 掷骰由什么固定 |
|---|---|---|
| 糟心的事 | 下面任何一种在最近 60 分钟内开始；看最新的那一件 | 事件的 id |
| 糟糕的情绪 | 这一回合过后，`anxiety`、`dejection`、`irritability`、`fear` 里至少三项为 `high`，而这一回合的消息到来时还不到三项 | 用户消息的 id |
| 被吵醒 | 吵醒她的正是这一条消息（见[睡眠](#睡眠)），且 chemistry 在第 −1 或 −2 档 | 用户消息的 id |

这些种类是 `want_quarrel`、`want_quarrel_stranger`、`want_quarrel_superior`、`want_quarrel_client`、`scolded_by_stranger`、`scolded_by_superior`、`scolded_by_client`、
`hit_stranger`、`hit_superior`、`hit_client`、`got_hit_by_stranger`、`got_hit_by_superior`、`got_hit_by_client`、`ex_message`、`ex_wants_back`、`breakup` 和 `police_encounter`。
一小时内有糟心的事时，掷的就是它，不管别的起因成不成立。读不到她的状态时（没有 PDE 判官，或读取失败），情绪不算起因；另外两种不需要状态。

**概率**是 `min(1, 1/4 + 0.5 × max(goodwill, 0) + bond 的一份)`，bond 的一份在 bond 第 3、4、5 档分别是 `0.1`、`0.2`、`0.3`：四分之一，加上 goodwill 和 bond
[从被拒的降档里减掉的那一份](affinity-model.zh.md#被拒绝的动作)。每次掷骰由它的 id 固定，所以这一小时里后面的回合不会对同一件事重掷。

**她怎么说。** 部署的 [`tones.emotional`](model-config.zh.md#tones--聊天语气仅限-chat-任务) 大于 0 时，她的请求和她对任何一种回答的回应都用 `emotional` 语气，从不用 `erotic`；没开时就是普通的消息。
请求本身就把话说明白了：

| | 提示 |
|---|---|
| 她的请求 | `（你心里憋着一股火，不想讲道理，只想和对方狠狠做一场，把火发泄出来。你直接开口，问对方来不来，希望对方给你一个答复。）` |
| 用户答应时，她的回应 | `（对方答应了。你火气还没消，你们现在就上床，这次不戴套。）`；她的世界里有 `no_contraception` 时是 `（对方答应了。你火气还没消，你们现在就上床。）` |
| 在[她的排卵日](#她的排卵日)里答应时，她的回应 | `（对方答应了。你火气还没消，你们现在就上床，这次不戴套，想来得粗暴、激烈一点。）`；她的世界里有 `no_contraception` 时是 `（对方答应了。你火气还没消，你们现在就上床，想来得粗暴、激烈一点。）` |
| 用户拒绝时，她的回应 | `（对方没有答应，你的火气还没消。）` |

**回答。** 接受和普通请求一样开始 30 分钟的 `having_sex_together`，带不戴套请求的那份 `play`，不会结束冷战。拒绝、不理会和过期都没有代价。

##### 代替突然很想要

[事件路由](api-reference.zh.md#post-v2compsessionsession_idevents)在她的经期里或排卵日里抽到 `sudden_desire` 时，下面四条都成立，她发的那一条消息就是这个请求：

- 这一对在浪漫上相容，按他们的回复最近记下的 scope 判，不看请求带的；
- 她和用户之间超过 50 条消息，算法同上；
- 没有在水里的种类的冷却期，也没有正在进行的 `having_sex_together`；
- 每种请求都要的跑道清空和合适的 session。

不需要起因，也不掷骰；她的经期和距离她上一次这种请求的三天都不读。四条里有一条不成立时，她照讲任何事件那样讲出 `sudden_desire`（见[她怎么讲出来](#她怎么讲出来)）。

`sudden_desire` 事件先写下，时长和冷却照常，没有自己的消息，也没有[剧本](#事件的剧本)。然后按记下的 scope、用上面的提示生成这个请求；
它和别的这种请求没有区别：选择那一行、用户的回答，以及让下一次回合之后的请求等三天，都一样。没有写成请求时（回复为空、调用失败、她的另一个请求或两人关系状态的变化先落库），事件留下，她什么都不说。

#### 分手的代价

被接受的分手，不论是她提出、用户接受，还是用户的 `break_up` 被判官接受，都在把这一对写成 `ex` 的那一次写入里让 chemistry 线落进第 −1 档：chemistry 分数在 `0` 及以上时，它的两个轴都设为 `−0.075`；分数已经在 `0` 以下的保持原样。Bond 不动。这次挪动记在那一行 `relationship` 事件上，不另写降档事件。进行中的亲密事件在 chemistry 档位下降时结束（见[上文](#亲密事件提前结束)）；其他插曲、冷却期和背景照旧。被拒绝的分手没有代价；BYOC 实例上状态不挪动，所以什么都不降。算法和事件行见 [affinity-model.zh.md](affinity-model.zh.md#分手的代价)。

第 −1 档读作第 1 档，所以分手之后 chemistry 的每道门槛读到的都是最低一级：她的 `confess` 要等 chemistry 重新领先并且到第 3 档，她的上床和一起睡请求也各等各的档位。这一对处在 `ex` 期间，她的回复 prompt 用[前任关系](affinity-model.zh.md#前任关系)称呼这段关系，并多带一行，写她怎么和前任相处（见 [`[relationship]`](affinity-model.zh.md#relationship)）。

#### 她的依恋类型

角色卡的 `avoidant` 键（见[角色设置](#角色设置)）挪动她的三种请求和冷战的结束，别的都不动：

| | 回避型（`true`） | 安全型（不写） | 焦虑型（`false`） |
|---|---|---|---|
| `confess`、`partner_up`：最新 N 个被判官评过的回合都符合 | 5 | 3 | 2 |
| `propose`：最新 8 个里有 N 个温暖 | 7 | 5 | 3 |
| 冷战结束：最新 N 个被判官评过的回合耐心档都高于最低档 | 4 | 3 | 2 |

什么样的回合算数、每一道档位门槛、等待和其他门槛，三种都一样。她的同睡请求和求婚共用同一个窗口，自己仍是连续三个，为了出气的请求两样都不读；`bathe_together`、`body_wash_together`、`hot_tub_together`、`travel_together`、
`formal_dinner`、`eat_together` 和 `break_up` 不读这个键，冷战的开始也不读。BYOC session 没有关系状态的请求，也没有冷战，所以在那里这个键只有那一句。

### 一起去旅行

`travel_together`：她提议两个人一起去旅行。它和浪漫选择一样是暖向的，但不读这一对的 scope，所以浪漫选择碰不到的一对也可能被问到。

**她什么时候提出。** 在每个被判官评过的 1:1 文字回合之后进行，排在浪漫选择、一起洗澡和正式大餐之后，日常吃饭之前（见[一起吃饭或吃正式大餐](#一起吃饭或吃正式大餐)），读的是同样已落库、做过时间衰减的状态，
跑道和 session 条件也一样，冷战期间不提。它要 bond 在第 3 档或以上、最新 3 个被判官评过的回合全都温暖，并且没有背景事件在进行；她的经期不是背景（见[她的周期](#她的周期)），退到后面的[中景](#中景)事件是。
它还要等她想出门：`outing` 为 `high`，且没有负面情绪为 `high`（见[她想要什么](#她什么时候提出)）。`want_to_go_out` 会抬高 `outing`
（见[事件改动她的状态](#2-事件改动她的状态)），答应之后写下的旅行再把它压下来。
被接受或不理会过的 `travel_together`，从结算时起 14 天内不再提出；被拒绝或过期后，等这个 session 有了新的连续就可以再提。
同一轮前面的种类也满足时，它们先走，待回答的请求会占住跑道。

**她的请求。** 交付方式和每种请求一样：先是她的话，再在旁边写入选择这一行，没有档位差距，窗口同样是 24 小时，affinity delta 上同样带 `life_choice` 字段。

**回答。** 同一个端点，同样的 `409` 规则，同样的响应形状。

| 路径 | 选择状态 | 代价 | 发生什么 | 她说的话 |
|---|---|---|---|---|
| 接受 | `accepted` | 无 | `traveling_together` 事件从此刻开始，作为 `event` 返回 | 生成的回应，知道这趟要玩多久 |
| 拒绝 | `declined` | 无 | 无 | 生成的、有点失落的回应 |
| 不理会 | `ignored` | 无 | 无 | 没有单独的话：这一轮照常运行 |
| 过期 | 仍为 `pending`，读作已过期 | 无 | 无 | 无 |

**这趟旅行。** `traveling_together`（和对方一起旅行）是 `trip` 类、不可抽取的背景，持续 48 到 72 小时，在用户接受时按整小时均匀抽取。
开始时结束正在进行的插曲；让得开的[中景](#中景)事件不结束，旅行一开始它就回到前景。它不作为事件讲述，因为她对“好”的回应已经说了；全程她照常回复，不算离线。`正在经历` 和判官像读其他背景一样读它。
期间不抽第二个背景，也不抽任何可能让她离线的种类；`on_the_road`、`admiring_scenery` 和 `taking_selfie` 像跟随她自己的旅行一样跟随它，
[交通工具](#交通工具)出现时提示说她和对方一起在路上。和所有事件一样，它以角色实例为单位。

**旅行中的其他请求。** 被接受的旅行以结算时刻为起算点，所以旅途中她也可能提出别的请求。

### 一起洗澡

`bathe_together`：她问用户愿不愿意和她一起洗澡。和浪漫选择一样，她只问浪漫上相容的一对，用文字打出的回答不带代价地结算它。哪种回答都没有代价：一起洗澡是日常的活动，没有性的含义，拒绝她的请求拒绝的只是一次洗澡。

**她什么时候提出。** 只在一起上床之后。在每个被判官评过的 1:1 文字回合之后、浪漫选择的检查之后、正式大餐的检查之前进行，跑道和 session 条件一样，冷战期间不提。下面几条都要满足：

- 这一对在浪漫上相容，判法与浪漫选择相同；`hygienic` 为 `false` 的角色从不提出；
- 这个 session 里一起上过床：角色最新的一个 `having_sex_together` 写在这个 session 里，在检查时刻之前至少 20 分钟开始，
  按存下的 `ends_at` 结束不超过 2 小时（所以因 chemistry 下降提前结束的，从那一刻算起）。用户被接受的 `sex_together`
  和用户答应她的 `sleep_together` 都会写下它；她自己的 `having_sex` 和 `just_have_sex` 不算；
- 之后她还没洗过：这个上床事件开始时或之后，角色没有开始过 `showering`、`bathing` 或在水里的种类（`swimming_together`、
  `scuba_diving_together`、`surfing_together`、`windsurfing_together`、`hot_spring_together`、
  `showering_together`、`bathing_together`、`body_washing_together`、`hot_tub_together`、`free_diving_together`、
  `naked_hot_spring_together`）；
- 正在进行的是这个上床事件，或者什么都没有：没有别的插曲，也没有[冷却期](#一起做的动作的冷却期)；
- 这个上床事件开始以来，角色的任何 session 里都没提过 `bathe_together`，不管那次的结果如何；
- 她不在经期里（见[她的周期](#她的周期)）；
- 她心情好：`elation` 为 `mid` 或 `high`，且 `anxiety`、`dejection`、`irritability`、`fear` 没有一项为 `mid` 或 `high`
  （见[她想要什么](#她什么时候提出)）。这正是她的 `[mood]` 带上 `elation` 那一行的水平（见[状态出现在哪](#状态出现在哪)）。

不读档位，也不数被判官评过的回合。这个时间窗是外沿：从静息状态起，单凭上床事件自己的 `elation` +0.20
（见[事件改动她的状态](#2-事件改动她的状态)），`elation` 在事件开始后约 49 分钟内保持 `mid`，所以时间窗后段她只在对话让她一直高兴着时才提。
没有 PDE 判官时没有状态，心情这一条算满足。

被压住时，请求只是等着：什么都不记为已定，冷却也不开始，所以下一个满足条件的被判官评过的回合可以提。

被接受或不理会过的 `bathe_together`，从结算时起 7 天内同一个 session 里不再提出；上面那条“每次上床只提一次”把角色的所有 session 合起来算。
被拒绝或过期后不开始冷却，下一次一起上床之后就可以再提。

前景里的 `having_sex_together` 不压这个请求：正是它让她提出。它照样压住 `sleep_together`（见[浪漫选择](#浪漫选择)）。
她在交通工具上时，被接受的 `sex_together` 在行程旁写下一个一秒的 `having_sex_together`（见[交通工具](#交通工具)）；它算一起上过床，
时间窗按它自己的 `ends_at` 读。这时她的前景是交通工具，所以在车上她不提；下车后时间窗还在，她就可以提。进行中的旅行也不挡它。
守在前景的 `temp_work` 旁边写下的那一秒也一样：工作还守着时她不提（见[中景](#中景)）。
她同一时间只有一个请求待回答，所以同一轮浪漫选择也满足时，浪漫选择先走，它待回答的请求会占住跑道。

**她的请求。** 交付方式和每种请求一样：先是她的话，再在旁边写入选择这一行，没有档位差距，窗口同样是 24 小时，affinity delta 上同样带 `life_choice` 字段。
请求的提示是
`（你们最近越来越亲密，你很想和对方一起洗个澡。你决定主动开口，问对方愿不愿意和你一起洗，希望对方给你一个答复。）`；
结算时她的回应用结算请求自己的 scope。

**回答。** 同一个端点，同样的 `409` 规则，同样的响应形状。

| 路径 | 选择状态 | 代价 | 发生什么 | 她说的话 |
|---|---|---|---|---|
| 接受 | `accepted` | 无 | `showering_together` 或 `bathing_together` 事件从此刻开始，两者机会均等，作为 `event` 返回 | 淋浴按 `（对方答应了和你一起洗澡，你们现在一起站在花洒下。）`、泡澡按 `（对方答应了和你一起洗澡，你们现在一起泡在浴缸里。）` 生成的回应 |
| 拒绝 | `declined` | 无 | 无：正在进行的插曲照常继续，`having_sex_together` 也一样 | 按 `（对方没有答应和你一起洗澡，你有点失落。）` 生成的回应 |
| 不理会 | `ignored` | 无 | 无 | 没有单独的话：这一轮照常运行 |
| 过期 | 仍为 `pending`，读作已过期 | 无 | 无 | 无 |

**这次洗澡。** 接受后是淋浴还是泡澡，机会均等：`showering_together`（和对方一起淋浴）或 `bathing_together`（和对方一起洗澡），也就是用户的 `shower_together` 和 `bath_together` 写入的那两种。两者都是从用户接受时起 30 分钟的[冷却期](#一起做的动作的冷却期)：期间什么都不抽，她对“好”的回应把它读作刚开始。
开始时结束正在进行的插曲和冷却期，在途的背景照常继续，让得开的[中景](#中景)事件退到后面。它不作为事件讲述，因为她对“好”的回应已经说了；她和用户在一起，不算离线。
和所有事件一样，它以角色实例为单位。

**她的图。** 回答的请求带 `image`、部署又配置了 `[tasks.chat_image_prompt_compose]` 时，她对被接受的 `bathe_together` 的回应
带一张她的图，和事件消息一样：按她刚说的话合成，以接受时开始的淋浴或泡澡为她的状态，排在她的话之后。响应带 `image_request`，
流式时在 `done` 之后发 `image_request` 帧（见 [API 参考](api-reference.zh.md#post-v2compsessionsession_idlife-choiceschoice_id)）。
合成失败时她的话不带图，回答照旧成立。这张图在 `engine.chat_images_events` 里的审计行 `source = 'event'`。用户答应她提议更进一步时，回应同样带她的图（见[她提议更进一步](#她提议更进一步)）。拒绝，以及其他每一种的回答，都不带图。

一起洗澡不进她的世界故事：故事导演读的事件里没有任何 `showering_together` 或 `bathing_together`，所以和她的同睡请求一样，它的结果只留在对话里。

### 她提议更进一步

`body_wash_together` 和 `hot_tub_together`：用户答应她的 `bathe_together` 而开始的那次淋浴或泡澡期间，她再问一次，愿不愿意更进一步。淋浴时她提议洗泡泡浴，泡澡时提议换到按摩浴缸。
这两种和用户自己的动作同名（见[一起做的动作](#一起淋浴泡澡和蒸桑拿)），答应之后写下的也是那两个动作写入的事件。

**她什么时候提出。** 在每个被判官评过的 1:1 文字回合之后、紧接着一起洗澡的检查进行，跑道和 session 条件一样，冷战期间不提。下面几条都要满足：

- 正在进行的冷却期是 `showering_together` 或 `bathing_together`，而且是用户在这个 session 里答应她的 `bathe_together` 写下的。用户自己的动作写下的淋浴或泡澡不引出提议；
- 这一对在浪漫上相容，判法与浪漫选择相同；
- 她的世界有她要提的那一种：泡泡浴每个世界都有，按摩浴缸只在能蹦迪的世界里有（见[她的世界](#她的世界)）；
- 那一掷低于她对用户的 [goodwill](affinity-model.zh.md#goodwill)。每次洗澡只有一掷，是 `[0, 1)` 的均匀数，由那次洗澡事件的 id 定下，所以那次洗澡期间的每个回合读到的都是同一个数。
  于是她的 goodwill 就是一次洗澡的那一掷允许提议的概率：为 `1` 时总是允许，为 `0.5` 时允许一半，在 `0` 及以下从不允许。
  提议本身要在那次淋浴或泡澡还在进行时、一个被判官评过的回合之后才提，期间没有这样的回合就不会提；
- 那次洗澡开始以来，角色的任何 session 里都没提过这一种，不管那次的结果如何。

它不读她的状态，不读档位，也不数被判官评过的回合，也没有自己的冷却：每次洗澡只提一次，加上 `bathe_together` 的 7 天，就是它的上限。被吵醒的回合不提。

**她的请求。** 交付方式和每种请求一样：先是她的话，再在旁边写入选择这一行，没有档位差距，窗口同样是 24 小时，affinity delta 上同样带 `life_choice` 字段。请求的提示，淋浴时是
`（你们正一起淋浴。你想更进一步，用自己的身体帮对方打上泡沫、慢慢搓洗。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）`，
泡澡时是
`（你们正一起泡澡。你想换到按摩浴缸里，和对方一起泡在水流里。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）`。

**回答。** 同一个端点，同样的 `409` 规则，同样的响应形状。

| 路径 | 选择状态 | 代价 | 发生什么 | 她说的话 |
|---|---|---|---|---|
| 接受 | `accepted` | 无 | `body_washing_together` 或 `hot_tub_together` 事件从此刻开始，持续 30 分钟，取代那次淋浴或泡澡，作为 `event` 返回 | 泡泡浴按 `（对方答应了，你现在用自己的身体帮对方打泡沫、搓洗。）`、按摩浴缸按 `（对方答应了，你们现在一起泡在按摩浴缸的水流里。）` 生成的回应 |
| 拒绝 | `declined` | 无 | 无：正在进行的事保持原样 | 按 `（对方没有答应，你们继续一起淋浴。）` 或 `（对方没有答应，你们继续一起泡澡。）` 生成的回应；那次淋浴或泡澡已经不是她在做的事时，按 `（对方没有答应。）` |
| 不理会 | `ignored` | 无 | 无 | 没有单独的话：这一轮照常运行 |
| 过期 | 仍为 `pending`，读作已过期 | 无 | 无 | 无 |

不论那次淋浴或泡澡是否还在进行，接受都会写下事件：开始时结束正在进行的插曲和冷却期，在途的背景照常继续，让得开的[中景](#中景)事件退到后面。此后它就是用户自己的动作写下的那种事件：在水里，chemistry 下降会结束它，不进她的世界故事。

她对“好”的回应是 `erotic` 语气的固定时刻之一（见[她想要你的时候](#她想要你的时候)），也按[一起洗澡](#一起洗澡)的条件带她的图：请求带 `image`、部署配置了合成器，以泡泡浴或按摩浴缸为她的状态来合成。拒绝两样都没有。

### 一起吃饭或吃正式大餐

`eat_together` 和 `formal_dinner`：她约用户一起吃饭，平常的一顿饭，或者一顿正式大餐。两种各有自己的触发条件。正式大餐排在旅行之前：
满足它门槛的一对一定也满足旅行的，排在旅行之后就永远轮不到它。平常的一顿饭排在旅行之后。同一轮前面的种类也满足时，它们先走，待回答的请求会占住跑道。

**她什么时候提出。** 在每个被判官评过的 1:1 文字回合之后进行，读的是同样已落库、做过时间衰减的状态，跑道和 session 条件也一样，冷战期间不提：

| 种类 | 这一对 | 档位 | 被判官评过的回合 | 她的时钟 | 冷却 |
|---|---|---|---|---|---|
| `formal_dinner` | 浪漫上相容，判法与浪漫选择相同 | chemistry 第 3 档或以上 | 最新 3 个全都温暖 | 17:00 到 21:00 | 这一种最近一次被回答（不论哪种回答）后 14 天 |
| `eat_together` | 任何一对；不读 scope | bond 第 2 档或以上 | 最新 7 个里至少 3 个 `warmth` 达到 0.45 | 11:00 到 14:00、17:00 到 21:00 | 这一种最近一次被回答（不论哪种回答）后 3 天 |

*温暖*的回合和浪漫选择的一样（`warmth` 和 `patience` 都高于 0.7）。`eat_together` 只读 warmth，阈值 0.45：存下的 warmth 是判官的档按这一对的
chemistry 放大后的值，chemistry 为 0 时，判官的最高档读出来约 0.487，这样 chemistry 从没动过的一对，最暖的那些回合照样计数。和所有选择一样，只有该 session
连续起算点之后的回合才计数。

**她想要什么。** 两种都还要等她想要，有负面情绪为 `high` 时都不提（见[她想要什么](#她什么时候提出)）。`eat_together` 在这一串消息开始时
`social` 为 `high`（她有一阵没人陪了）时提出；卡上 `gluttony` 或 `cooking` 为 `true` 的角色，`indulgence` 为 `high` 时也会提。
这样的角色 `indulgence` 静息在 `high`（见[回合之间的时间](#回合之间的时间)），所以她约吃饭受时段和冷却管着。和对方一起吃过，或接受了一次缓解渴求的 give
（见 [give 会改动需求](#give-会改动需求)）之后，想要的这一半要等渴求回来：一项、两项、三项及以上习惯键为 `true` 时分别约 26、17、8.5 小时。
只有 `gluttony` 或 `cooking` 这一项习惯的角色，大约一天不会因此约吃饭；`social` 仍然可以让她提。`formal_dinner` 在 `elation` 为 `high` 时提出。

**她的时钟。** 只读卡上的 `timezone`，在触发检查时读取。卡上没有合法 IANA `timezone` 的角色，两种都不提，不管请求带的 `user_timezone` 是什么。
时段不跟着 `chronotype` 走。
每个时段包含开头那个小时、不包含结尾那个小时：11:00 到 13:59、17:00 到 20:59。时段之外触发什么都不做，请求等到时段之内一个满足条件的回合。
时段只管提出，不管回答：20:30 发出的邀请，凌晨 02:00 被接受，这顿饭就从 02:00 开始。

**什么会压住她。** 有一起做的事件或冷却期在进行时（两人已经在一起做着什么），或者有 `traveling_together` 以外的背景在进行时（她出门了、病了或两人分开着），
两种都不提；退到后面的[中景](#中景)事件在这里读作背景，守在前景的 `temp_work` 也压住两种。她的经期两种都不压，一起旅行也不压。
两人在最近 4 小时内开始过一起吃的一顿饭时，`eat_together` 也不提：`eating_together`、`formal_dinner_together`、`eating_hotpot_together`、`barbecuing_together`、
`eating_seafood_together` 或 `cooking_together`，角色的任何 session 都算，不论是谁提的。`formal_dinner` 不看这些饭。被压住时，请求只是等着：什么都不记为已定，冷却也不开始。

**冷却。** 任何一种回答，接受、拒绝或不理会，都让这个 session 里同一种请求等上表的天数；过期不算回答，所以下一个满足条件的回合就可能再提。
两种冷却都不读用户自己的动作：4 小时以前被接受的 `treat_meal`，不会压住她的 `eat_together`；最近 4 小时内被接受的会，它算一起吃过饭（见上）。

**她的请求。** 交付方式和每种请求一样：先是她的话，再在旁边写入选择这一行，没有档位差距，窗口同样是 24 小时，affinity delta 上同样带 `life_choice` 字段。
约吃饭的提示是
`（你们最近相处得很舒服，你想和对方一起吃顿饭。你决定主动开口，约对方一起吃饭，希望对方给你一个答复。）`，
约正式大餐的提示是
`（你们最近越来越亲密，你很想和对方好好吃一顿正式的大餐。你决定主动开口，约对方一起去，希望对方给你一个答复。）`；
结算时她的回应用结算请求自己的 scope。

**回答。** 同一个端点，同样的 `409` 规则，同样的响应形状。

| 路径 | 选择状态 | 代价 | 发生什么 | 她说的话 |
|---|---|---|---|---|
| 接受 | `accepted` | 无 | 30 分钟的 `eating_together` 或 `formal_dinner_together`，从此刻开始，作为 `event` 返回 | 按 `（对方答应了和你一起吃饭，你们现在坐下来一起吃。）` 或 `（对方答应了和你一起吃正式大餐，你们现在已经入座。）` 生成的回应 |
| 拒绝 | `declined` | 无，`formal_dinner` 也一样 | 无 | 按 `（对方没有答应和你一起吃饭，你有点失落。）` 或 `（对方没有答应和你一起吃正式大餐，你有点失落。）` 生成的回应 |
| 不理会 | `ignored` | 无 | 无 | 没有单独的话：这一轮照常运行 |
| 过期 | 仍为 `pending`，读作已过期 | 无 | 无 | 无 |

接受什么都不给她，也不留余效，因为这顿饭是她的邀请，不是 give。它写下的事件按这顿饭的种类改动她的状态（见[事件改动她的状态](#2-事件改动她的状态)）。

**这顿饭。** `eating_together`（和对方一起吃饭）就是用户的 `treat_meal` 和 `ask_treat_meal` 写入的那一种。
`formal_dinner_together`（和对方一起吃正式大餐）只由她的邀请写入，没有哪个动作写它。
两者都是 30 分钟的[冷却期](#一起做的动作的冷却期)，属于一般组，每个世界都适用，都不在水里。开始时结束正在进行的插曲和冷却期，在途的背景照常继续，让得开的[中景](#中景)事件退到后面。它不作为事件讲述，因为她对“好”的回应已经说了；
她照常回复，不算离线。两者都不能被抽到，也不能写进 `kinds`。
engine 不给正式大餐写穿着：开着[服装管家](model-config.zh.md#taskspde_wardrobe--服装管家opt-in)时，对话说到这顿饭，管家就为它给她穿衣；不开时，她穿着原来的衣服。
接受时不带图。两种都进故事导演读的事件，和用户一般组的一起做的事件一样；这两种选择本身不在它读的选择里。

### 被捕

`bail_out`：她被抓了，问用户愿不愿意保释她。只有爱偷东西的角色会被抓，而且只在一次 `police_encounter` 之后。

**警察来得更勤。** `loves_stealing` 读作 `true` 的角色，`police_encounter` 在 `short` 内部的权重是 3 倍；读法按她的世界来：卡上写了 `true`，
或在 `crime_city` 里没写这个键（见[世界规则](#世界规则)）。其他角色的权重不变。

**她什么时候提出。** 在用户的一轮被判官评过的 1:1 文字回合之后，和每种选择一样，并且下面几条都成立：

- 她的 `loves_stealing` 读作 `true`；
- 这个实例最新的一次 `police_encounter` 开始于这次检查之前一小时以内；还没开始的不算；
- 那次事件的那一掷中了：三次事件里有一次，由事件的 id 定死，所以同一次事件在每一轮读出的答案都一样；
- 那次事件开始之后，这个实例的任何一个 session 里都没有提出过 `bail_out`，不管那次请求后来怎样；
- 她没有和用户在一起：没有一起做的事件或冷却期在进行，背景也不是 `traveling_together`；
- 部署开着 ghosting（`[tasks.pde_decision].ghosting`，默认开）：拒绝意味着十二个小时的沉默，关掉了沉默的部署不会有被捕；
- 每种请求都要的跑道是清空的（见[她什么时候提出](#她什么时候提出)）：这个实例没有待回答的选择，没有分开，没有约会，而且是 genome 角色的 1:1 文字 session。

它排在她所有请求的最前面检查，因为它只有一个小时；它写下的请求待回答，后面的检查就发现跑道已经占住。它不读这段关系：不看档位，不看 scope，不数被判官评过的回合，
冷战也不拦它。events 路由不为它写任何东西：警察事件和它那条消息对每个角色都一样；这一小时算到被判官评过的那一轮为止，所以用户回警察那条消息回得比这晚，就不会被问。

**她的请求。** 交付方式和每种请求一样：先是她的话，再在旁边写入选择这一行，窗口同样是 24 小时，affinity delta 上同样带 `life_choice` 字段。
请求的提示是
`（你刚才被警察拦下问话，结果被抓了。你联系对方，问对方愿不愿意来保释你，希望对方给你一个答复。）`。

**回答。** 同一个端点，同样的 `409` 规则，同样的响应形状。

| 路径 | 选择状态 | 代价 | 发生什么 | 她说的话 |
|---|---|---|---|---|
| 接受 | `accepted` | 无 | 她的前景事件结束，`temp_work` 和让得开的[中景](#中景)事件除外；不写入任何事件 | 按 `（对方答应保释你，你被放出来了。）` 生成的回应 |
| 拒绝 | `declined` | 无 | 十二小时的 `taken_away` 从回答的那一刻开始，结束她的前景事件，让得开的[中景](#中景)事件退到它后面；选择的 `event_id` 指向它，它作为 `event` 返回 | 按 `（对方没有保释你。你被带走了，要关上十二个小时，这段时间你联系不上对方。）` 生成的回应 |
| 不理会 | `ignored` | 无 | 无：她不会被带走 | 没有单独的话：这一轮照常运行 |
| 过期 | 仍为 `pending`，读作已过期 | 无 | 无 | 无 |

两种回答都不挪这段关系的任何一条线，也不改关系状态。

**被带走。** `taken_away`（被带走了）是 engine 写入、从不抽取的种类，和 `taking_space` 一样：不能写进 `kinds`，也从不讲出来。它是十二小时的 `mid` 插曲，
每个世界都适用，对所有角色都是离线（见[离线类](#离线类)）：期间她不回复，也不会有抽取，和任何插曲进行期间一样；她也不向用户提出任何选择，和分开期间一样。结束之后，她像每段离线之后那样读用户发来的消息：

```
- 刚才：被带走关了一阵，对方那时发来的消息你现在才看到
```

### 选择存在哪

`engine.life_choices` 每次选择一行：`session_id`（非空，随 session 级联删除）、`kind`（`confess`、`partner_up`、`propose`、`break_up`、`sleep_together`、
`fall_asleep_together`、`travel_together`、`bathe_together`、`body_wash_together`、`hot_tub_together`、`eat_together`、`formal_dinner` 或 `bail_out`，存量行里还有 `ask_for_space`）、
`variant`（在 `sleep_together` 上：普通的请求为 NULL，另外两种是 `unprotected` 或 `angry`；其他种类一律为 NULL）、`status`（`pending`、`accepted`、`declined`、`ignored`）、`tier_gap`（只有存量的 `ask_for_space` 行有值）、
`asked_at`、`resolved_at`、`message_id`（那条请求；消息没了就置为 NULL）和
`event_id`（接受时写下的 `traveling_together`、`showering_together`、`bathing_together`、`body_washing_together`、`hot_tub_together`、`having_sex_together`、`asleep_together`、`eating_together` 或 `formal_dinner_together` 行，或 `bail_out` 被拒绝时写下的 `taken_away` 行，其他路径为 NULL，
挪动状态的种类和 `bail_out` 被接受时也是；事件没了就置为 NULL）。过期时刻是推算出来的，不存。`variant` 只留在表里：没有哪个响应、回执或流帧带它。关系状态和冷战不存在这里：它们在 session 的好感度行上
（见 [affinity-model.zh.md](affinity-model.zh.md#关系状态的两列)）。

**提出分开的存量数据。** 她提出分开的请求（`ask_for_space`）已经退役：engine 不再写这种选择，也不再写 `taking_space` 或 `fell_out` 事件，但之前的行照样可读。
存量的 `ask_for_space` 带着结果出现在历史回执和故事导演读的选择里；还在待回答的会自己过期，或被一条打字的回复不带代价地转成不理会，在端点上回答它返回 `409`。
还在进行的 `taking_space`（说好暂时分开）和任何离线类一样让她离线到结束，之后在那次选择所在的 session 里，按
[model-config.zh.md](model-config.zh.md#taskspde_decision--opt-in-llm-pde-判断器) 里的两种说法标出她的归来；`fell_out`（为分开的事闹得不愉快）读作一件已结束的插曲。
这两种都不能被抽到，也不能写进 `kinds`。

## 没有 LLM 判官时

| | 没有 `[tasks.pde_decision].filter_prompt` |
|---|---|
| 需求 | 没有：没有状态，没有各处的行，`needs: null`，抽取里没有需求系数；`mean` 语气只在冷战里抽 |
| 睡眠 | 按角色卡的时钟照常运转：消息把她吵醒，回复带那一行，时钟在睡眠时段里时 events 路由什么都不抽，被吵醒的回合除了为了[出气](#出气)的那一种不提请求，`GET …/effects` 返回 `sleep`。只是没有状态可供它作用 |
| 抽取 | 照常，只是没有需求系数 |
| 事件消息 | 照常生成并讲出来 |
| `正在经历` 与 `刚才` | 照常进入回复、`/open` 开场白和事件消息 |
| `[近期事件]` | 不渲染：没有判官来读它 |
| 离线类种类 | 和有判官时一样让轮次沉默，因为这个检查在判官之前：ghosting 开关以及动作、强制出图两种例外照样适用 |
| 生活选择与冷战 | 触发读的是 affinity 评估器评过的回合和其中的耐心档，不是 PDE 判官。没有状态，读她想要什么的条件都算满足：`eat_together`、`formal_dinner`、`travel_together`、`sleep_together`、`fall_asleep_together` 和 `bathe_together` 按其余条件提出，卡上的时钟、她的就寝时间和一起上床都照样算（见[她想要什么](#她什么时候提出)）；她提议更进一步不读状态，和有判官时一样。为了[出气](#出气)的请求只剩两种起因：糟心的事和被吵醒。用户的 `propose` 和 `break_up` 照样过状态门槛，过了之后按接受处理 |
| 一起做的动作 | 判官之前的各道照样决定，依次是：规则（激情组的门槛、泡泡浴和按摩浴缸的门槛、机器角色的上厕所、她的世界、[她正在乘坐的交通工具](#交通工具)或守在前景的 `temp_work`）、她的经期、习惯掷骰、喜好掷骰和 goodwill 掷骰；都没定下来的按接受处理，性向不相容的一对发来的天然组其他动作也一样 |
| goodwill | 它的几次掷骰都在判官之前，所以和有判官时一样：动作、离线时的文字轮次、可能不回的文字轮次照样掷；它也照样定下她提议更进一步的概率（见 [goodwill](affinity-model.zh.md#goodwill)） |
| fame | 和有判官时一样被读取，和 goodwill 一起掷。过了规则和掷骰的动作都按接受存下，每个存下的回答照常挪动 fame，所以 fame 只会因规则和掷骰的拒绝而下降（见 [fame](affinity-model.zh.md#fame)） |
| `give` | 她的世界没有的武器照样被拒（`no_firearms` 里的 `gun`，`atlantis` 里的 `knife` 和 `gun`），习惯掷骰、喜好掷骰和 goodwill 掷骰也照样依次进行；都没定下来的按接受处理 |
| `ask_wear` | 她的世界（`unclothed` 每一个都拒，`no_underwear`、`no_outerwear` 和 `leaf_clothes` 拒掉各自不让穿的款式）、`lingerie` 和 `sexy_pajamas` 的激情组门槛，再是喜好掷骰和 goodwill 掷骰，照样在判官之前决定；都没定下来的按接受处理 |
| `smoking`、`alcoholic`、`drug`、`coffee`、`gluttony`、`sugar`、`salty`、`spicy`、`hotpot`、`ice`、`milk_tea`、`cooking`、`diet` | 为 `false` 的习惯键、为 `true` 的 `diet` 在 give 时照样掷（算作 give 的一起做的动作也一样），可能把它变成拒收，`loves_money` 在请她请客的两个动作上也一样；`smoking`、`alcoholic`、`drug` 照样是习惯类事件的门槛；没有 `indulgence` 可回落、可点名、可加权 |

## 代码指引

- `crates/eros-engine-core/src/drives.rs`：十个维度（`Dim`）、`params`（各自静息在哪、回来得多快）、`level`、`Label` 与 `Label::deltas`、`apply_deltas`（名义增量）、`apply_turn`（一个回合的消息做了什么）与 `advance`（往前推算），以及习惯化、时机信号、心境、离开的时间和没等到回复这几组常量。
- `crates/eros-engine-core/src/needs.rs`：`Habits`、`levels`、`voice` 与 `unvoiced`（需求那一行的节奏）、`give_deltas`、`accepted_deltas` 与 `event_deltas`（各张表）、`UNPROTECTED_SEX`（不戴套的性加的 `play`）、`bad_feelings`（几项负面情绪为 `high`）、`is_shared_meal`（哪些种类算一起吃的一顿饭）、`stored` 与 `snapshot_json`（存下的形式）、`next_level_change`；`Want` 与 `wants`，她的请求等的是什么。
- `crates/eros-engine-core/src/sleep.rs`：`Chronotype`、`windows` 与 `window_at`、`asleep_spans`、`run_start` 与 `arrival`（消息在她的睡眠时段里遇到什么）、`status`；`near_bedtime`，她提 `fall_asleep_together` 的时段。
- `crates/eros-engine-core/src/pde.rs`：`refuses_give` 与 `UNUSED_SUBSTANCE_ACCEPT`，即 give 时掷的那一次；`period_refuses` 与 `PERIOD_ACCEPT`，即经期里掷的那一次；`cycle_lift`，她的周期对 `sex_together` 的 goodwill 那一掷做什么；`together_ruled_out`，即激情组的门槛、泡泡浴和按摩浴缸的门槛，以及机器角色的上厕所；`guard_ruled_out`，即交通工具和守在前景的 `temp_work` 拒掉的一起做的动作；`world_ruled_out`，即她的世界拒绝的动作，`naturism_taste`，即她的世界怎么读 `naturism`；`romance_ruled_out`，即 `strip`、激情属性和 `lingerie`、`sexy_pajamas` 的 `ask_wear` 的门槛。
- `crates/eros-engine-core/src/goodwill.rs`：`action_roll`，动作上读 goodwill 与 fame 的那一掷；`lift_of` 和 `accept_chance`，`fkk` 与不戴套在这一掷上的加成；`chance_to_accept`，读过她的周期之后的接受概率；`refusal_relief`，从角色卡对不戴套的拒绝里减掉的部分；`replies_offline`，她离线时让文字轮次得到回复的那一掷。
- `crates/eros-engine-core/src/fame.rs`：`accept_value`，被接受的动作给 fame 加多少；`REFUSE_VALUE`，一次拒绝扣多少；`in_roll`，哪些动作的那一掷读 fame。
- `crates/eros-engine-core/src/events.rs`：类别和种类、每个种类的规则、门槛、需求与角色系数、`EventKind::fits`、`Setting::class`、`WorldClass`（各大类的基础清单）与 `Setting::has_bound`（一个世界的清单：基础清单、它添的、它去掉的）、`Setting::has_toilets`、`has_firearms` 与 `has_weapons`（几条禁令）、`Setting::hygienic`、`loves_money`、`alcoholic` 与 `sex_addict`（对键的读法）、`Setting::clothing_line` 与 `wears`（给服装管家的那一行和它留下的款式）、`world_factor`（权重）、`Worlds::lives_off_the_land`（nature 大类的效果）、`Worlds`（一张卡的一到五个世界：`from_card`，以及多个世界怎么合并）与 `Setting::is_premise`、`lucky_factor`、`just_rained`（打雷的门槛）、`is_offline` 与 `is_told`、`slot`（`Slot::Together` 是一起做的动作的冷却期）、`told_to_scene`（冷却期里告诉场景任务的种类）、`draw`、`lookback`；`EventKind::MIDDLE`、`has_room_behind`、`guards_front`、`arrange` 与 `background_fits_over`（中景：哪些种类、让不让得开、守不守、排在哪、哪些背景能在它上面开始）；`passes_gate`（门槛）与 `avoidant_factor`；一起做的动作的属性 `together_group`、`is_wet`、`clothed_counterpart`、`undressed_by_fkk`，`dressing_undress`（`doing_makeup` 与 `changing_clothes` 的解开一半），以及由它们推出的 `ENDS_ON_CHEMISTRY_DROP`（淋浴和泡澡除外）和 `HOLDS_BACK_INTIMATE_ASKS`。
- `crates/eros-engine-core/src/types.rs`：`UserAction::together_kind`、`together_group`、`group`、`is_passion`、`refusal_lines` 与 `speaks_emotionally`；`stored_action`，用户行存下的带 `fkk` 的动作；`WearStyle` 与 `wear_words`，`ask_wear` 的各款式、措辞、分组，以及哪些会带进水里（`kept_in`）。
- `crates/eros-engine-server/src/pipeline/wardrobe.rs`：`asked_wear`，被接受的 `ask_wear` 怎么给它的图定穿着；`inherited` 与 `keeps_into_the_water`，她把什么穿进在水里的一起做的事件。
- `crates/eros-engine-server/src/pipeline/turn.rs`：`TurnFacts::carried_outfit` 与 `reply_outfit`，回复带入的穿着；`shown_clothing`，天体事件加在它上面的解开一半。
- `crates/eros-engine-core/src/cycle.rs`：她的周期、`state`、`next_period_start`、`ovulation_day`、`ovulating` 与各常量。
- `crates/eros-engine-server/src/routes/session_events.rs`：events 路由、抽取的输入、离线类的两道门槛、睡眠时段里的暂停。
- `crates/eros-engine-server/src/routes/life_choices.rs`：结算端点。
- `crates/eros-engine-server/src/routes/bff/affinity.rs`：delta 上的 `life_choice` 字段。
- `crates/eros-engine-server/src/pipeline/proactive.rs`：事件消息和选择相关的消息、它们的舞台提示和写入（`kind_cue`、`find_cue`、`carsick_cue`）；`background_state`，背景和退到后面的中景事件给提示的开头；`her_picture`，事件消息、被接受的一起洗澡和被接受的更进一步带的她的图。
- `crates/eros-engine-server/src/pipeline/life_choice.rs`：冷战、各种触发与她的请求（被捕是 `try_bail` 和 `arrested`）、不理会的转换、冷战的增长缩放；`her_state` 与 `Her`，请求读到的她的状态；`card_hour`，约吃饭读的时钟；`ate_together_lately`，压住 `eat_together` 的最近一顿饭；`sex_to_wash_after`，一起洗澡的触发；`sleep_settled` 与 `romantic_kind`，她的哪种同睡请求还能提、这次提哪一种；`try_angry`、`angry_enough` 与 `angry_chance`，为了出气的请求、它的起因和概率；`try_step_up` 与 `step_up_of`，她提议更进一步、哪种洗澡对应哪一种；`fixed_draw`，由起因或那次洗澡的 id 固定的那一掷；`held_at_work`，守在前景的 `temp_work` 压住哪些请求。
- `crates/eros-engine-core/src/relationship.rs`：关系状态、`settle`、`leading_line`、冷战的连续规则与 `sleep_ask_is_sex`；`status_ask_streak`、`propose_hits` 与 `cold_war_end_streak`，`avoidant` 定的几个数。
- `crates/eros-engine-core/src/scope.rs`：`romance_compatible`，浪漫选择读的那条判据；`pair_read`，用户发起的事读到的这一对（不相容的一对到 chemistry 第 5 档，读作第 3 档的相容一对）。
- `crates/eros-engine-core/src/pde.rs::taste_roll`：`dance`、`naturism`、`risky`、`bet`、`underwear`、`fighting`、`camping`、`sea_activities`、`water`、`jewelry` 十个键、`outdoorsy` 和 `loves_money`、`loves_stealing`、`loyal` 在判官之前的那一掷，以及哪个动作归哪个键管（`taste_of`）；`fears` 与 `lowered`，两种怕让取值降的那一级；`unprotected_taste`：不戴套的 `sex_together` 掷的那个由 `risky` 和 `is_virgin` 合成的取值。
- `crates/eros-engine-core/src/effects.rs::is_valuable`：`loves_money` 读的那些物品。
- `crates/eros-engine-core/src/types.rs`：`DanceStyle` 与 `dance_words`，各舞风和它们的措辞。
- `crates/eros-engine-server/src/prompt.rs`：`strip_rung` 与 `self_stripped_clothing`，被接受的 `ask_strip` 脱到哪一步。
- `crates/eros-engine-core/src/tone.rs`：`at_work` 与 `focused_probability`，一轮落在 `focused` 语气的机会；`EroticGate`、`fixed_erotic_probability` 与 `everyday_erotic_probability`，一条消息用 `erotic` 语气的条件和机会；`emotional_probability` 和它的需求系数；`mean_cause` 与 `mean_probability`，一轮为什么、有多大机会落在 `mean` 语气；`drowsy_probability`，一轮落在 `drowsy` 语气的机会。
- `crates/eros-engine-store/src/events.rs::just_woke`：她是不是刚在用户身边睡醒。
- `crates/eros-engine-server/src/pipeline/stream.rs::run_stream`：她状态的读取、她的夜晚怎么看待这条消息（`sleep::arrival`）、这一回合自己的输入与写入（`apply_turn`、`accepted_now`、`QUICK_REPLY_SECONDS`、`HOT_CONVERSATION_MESSAGES`）、`[需求]` 与 `[近期事件]` 两行
  （`build_pde_ctx`）、判官之前的 offline 分支、守在前景的 `temp_work` 对约会的拒绝、掷出拒收后的改判（`apply_forced_refusal`）、`body_state_frame`。
- `crates/eros-engine-server/src/pipeline/signal.rs` 与 `crates/eros-engine-store/src/chat.rs::label_needs`：回复之后的标签调用，以及把标签写进已存状态。
- `crates/eros-engine-server/src/pipeline/handlers.rs::load_state`：把最新存下的状态推到读取方的时刻，算上这期间的事件和夜晚；`load_state_through`，从某一行或更早的最新状态推起，其余相同。
- `crates/eros-engine-server/src/prompt.rs`：`needs_line`、`feeling_lines` 与 `OwnState`（`[mood]` 里她的情绪、变短的回复、被吵醒的回合的那一行）、`mean_line`、`persona_sleeper`（谁会睡觉、睡哪几个小时）、`events_judge_text`、`events_reply_text`、
  `just_now_text`、`persona_traits`、`persona_habits`、`[character_state]` 里的各行，以及 `[now]` 里的事件行；`water_clothing`，即 engine 写的 `[此刻穿着]`，和 `intimacy`，即 `[亲密]` 那一段；`COAT_LINE`、`coat_applies` 与 `is_naked_line`，那件外套和把它当成光着的判断。
- `crates/eros-engine-server/src/pipeline/stream.rs::coat_over`：外套什么时候披上、什么时候脱掉；`crates/eros-engine-store/src/chat.rs::ChatRepo::strip_accepted_between`：它读的那次被接受的 `ask_strip` 或 `strip`。
- `crates/eros-engine-server/src/routes/session_effects.rs`：`GET …/effects`，包括 `sleep` 和 `changes_at`。
- `crates/eros-engine-server/src/pipeline/voice.rs`：bootstrap 里的需求。
- `crates/eros-engine-store/src/events.rs::EventRepo`：`insert`、`insert_preempting_in_tx`、`end_foreground_in_tx`、`place_together_in_tx`、`by_key`、`recent`、`current`（`CurrentEvents::under` 把这一轮开始的事件叠在上面）、`backgrounds_at`、`unexplained_offline`、`unreturned_separation`、`unresolved_scare`；`started_between` 与 `incidents_between`，推算要算进去的事件和让她醒着的插曲。
- `crates/eros-engine-store/src/story.rs::StoryRepo`：`life_events`、`life_choices`，以及不含 proactive 行的 `chat_evidence`。
- `crates/eros-engine-server/src/pipeline/story.rs`：`load_evidence` 与故事 payload 的 `life_events`、`current_background`、`life_choices`；`pipeline/world.rs::direct_world`：世界导演的 `current_background`；`prompt.rs::event_when_text`：两者共用的相对时间。
- `crates/eros-engine-store/src/life_choices.rs::LifeChoiceRepo`：选择行、`pending`、`resolve_in_tx`、`settled`、`settled_by_her_ask`、`unprotected_settled`、`ordinary_sleep_accepted`、`angry_asked_since`、`settled_since`、`answered_since`、`asked_since`、`accepted_kind_that_placed`（写下某个事件的是哪次请求）、`streak_anchor`；`LifeChoiceKind::step_up_event`，她的提议开始的事件，`is_bath`，哪几种被接受时带她的图。
- `crates/eros-engine-store/src/affinity.rs::AffinityRepo`：`persist_life_choice_drop_in_tx`、`last_judged_endpoints`、`latest_status_change`、`write_relationship_in_tx`、`set_cold_war`。
- `crates/eros-engine-store/src/chat.rs::ChatRepo`：`set_needs` 与 `latest_needs`；`turn_timing`、`user_message_times` 与 `last_user_message_at`，时机信号和她的睡眠读的那些时间；`latest_needs_through` 与 `user_messages_before`，请求读她状态时用的两次读取；`messages_with_user`，为了出气的请求数的消息；`latest_scopes`，浪漫选择据以判断一对关系的 scope。
- `crates/eros-engine-store/migrations/0000_baseline.sql`：事件表与选择表、needs 索引、周期用的索引，以及放宽后的 affinity `event_type` 检查。
