# Ghost 機制

[English](ghost-mechanics.md) · [中文](ghost-mechanics.zh.md)

角色决定这一轮**不**回复。要让对话像是在跟一个有自己状态的人说话，单个机制里数它起的作用最大。

默认由引擎决定，不问任何模型。她沉默有三种原因，按这个顺序判断：[离线类事件](#engine-强制的-ghost)让她碰不到手机；[goodwill 低](#因-goodwill-而-ghost)，她看到了却不想回；或者下面的分数说明她已经受够了，[掷骰](#掷骰)也落在沉默一边。第三种默认关闭，要由部署给它一个概率。

分数有多大分量，由 [`[tasks.pde_decision] mode`](model-config.zh.md#taskspde_decision--opt-in-llm-pde-判断器) 决定。默认的 `"decisions"` 下，分数只决定这一轮够不够格去掷骰，LLM 判官在沉默这件事上没有发言权。`"legacy"` 下，配了判官就由判官自己提出沉默，分数只是它的回退；没配判官就由分数单独决定。

## 為甚麼 ghost 重要

大多數 LLM 對話 UI 對甚麼都回。這會把用戶訓練成低成本發消息——反正無代價。eros-engine 的人格有有限的耐性、有限的好奇心，建模在好感度向量裡，兩個都低的時候就閉嘴。這個沉默同時做兩件事：

1. 推用戶把更多東西放進來（真正的對話，不是對著機械人速記）。
2. 讓關係感覺有質感——你會被 ghost，意味著你也可以贏回回覆。

## 評分公式

```
ghost_score = (1 − intrigue) × 0.4
            + (1 − patience) × 0.4
            + tension       × 0.2
```

- 高分＝角色无聊、烦躁，或处于摩擦期。
- 分數在 `[0, 1]` 範圍內。
- `intrigue` 与 `tension` 按不低于 `0` 读：低于零的轴按 `0` 计。

`intrigue` 跟 `patience` 權重相等（各 0.4）；`tension` 是個小修正（0.2）。實現：

```rust
// crates/eros-engine-core/src/ghost.rs
pub fn score(a: &Affinity) -> f64 {
    (1.0 - a.intrigue.max(0.0)) * 0.4 + (1.0 - a.patience) * 0.4 + a.tension.max(0.0) * 0.2
}
```

## 四層保護

光靠分数还不够格。四条规则按优先级依次检查：

```
1. message_count < 10            → 永遠不 ghost
                                    （關係還幼嫩）

2. ghost_streak ≥ 2              → 不連 ghost 第三次
                                    （连两次是允许的；第三次才会
                                      读成「她走了」的崖式体感）

3. last_ghost < 1 小時前          → 冷靜期
                                    （剛 ghost 過你，緩一緩）

4. 否則：
     基礎閾值          = 0.65
     若本会话 ghost 过：
       閾值 = 0.85               （门槛升高后，整段会话不再回落）
     score > 阈值 才够格
```

實現：

```rust
// 规则 1-3 单独成一个函数：因 goodwill 的 ghost 和 `legacy` 判官都受它约束，
// 不看分数阈值。
pub fn ghost_permitted(a: &Affinity, s: GhostSignals) -> bool {
    if s.message_count < 10 { return false; }
    if a.ghost_streak >= 2 { return false; }
    if matches!(s.hours_since_last_ghost, Some(h) if h < 1.0) { return false; }
    true
}

pub fn decide(a: &Affinity, s: GhostSignals) -> GhostDecision {
    if !ghost_permitted(a, s) { return GhostDecision::Reply; }
    let threshold = if s.hours_since_last_ghost.is_some() { 0.85 } else { 0.65 };
    if score(a) > threshold {
        GhostDecision::Ghost
    } else {
        GhostDecision::Reply
    }
}
```

这一轮够格时，`decide` 返回 `Ghost`。`decisions` 下它接着去[掷骰](#掷骰)；`legacy` 下由规则引擎决定时，它就是 ghost。

升高的门槛不会衰减：分支判断的是 `hours_since_last_ghost.is_some()`，`last_ghost_at` 只会被写入、从不清除，而好感度行与聊天会话一一对应——所以一个会话只要 ghost 过，之后整段会话的阈值都是 0.85（1 小时冷静期除外，那里规则 3 本来就强制回复）。

## 掷骰

`mode = "decisions"` 下，够格的回合按 `[tasks.pde_decision]` 的 `ghost_chance` 掷一次。它是 `0.0` 到 `1.0` 之间的数，也就是她沉默的概率。**默认是 `0.0`：引擎从不因分数沉默。** 设为 `1.0` 时，够格的回合全都 ghost。掷不掷与有没有判官 prompt 无关；掷出沉默的回合什么都不问判官。

只有同时满足下面每一条的回合才掷：

- 不带用户动作，也不带 `image.force = true`；
- `ghosting` 开关打开，且这一轮不在[约会](activities.zh.md)里；
- 她不欠回复，标准与[因 goodwill 而 ghost](#因-goodwill-而-ghost) 相同；
- goodwill 没有刚刚让它越过 [engine 强制的 ghost](#engine-强制的-ghost)；
- 分数够格：[四层保护](#四層保護)走到最后得出 `Ghost`。

**规则 1 的保护一结束，也就是这一轮之前已有十条用户消息时，新关系就够格。** `message_count` 数的是这一轮自己那条之前的用户消息，所以最早够格的是用户的第十一条消息。这时 `intrigue` 是 `0`，`patience` 静息在 0.2436（空的 bond 线上的中间一档）：

```
score = (1−0)×0.4 + (1−0.2436)×0.4 + 0×0.2
      = 0.4 + 0.3026 + 0
      = 0.7026
```

`0.7026 > 0.65`。所以 `ghost_chance` 大于 `0` 时，她可能对刚认识的用户沉默，直到 `intrigue` 或 `patience` 升上去。定这个概率时要把这一点算进去。

分数够格之后会怎样：

| `mode` | 有判官 prompt | 没有判官 prompt |
|---|---|---|
| `"decisions"` | 掷骰 | 掷骰 |
| `"legacy"` | 分数本身不起作用：由判官提出，`ghost_permitted` 可以否决；只有判官调用失败时才看分数 | 每次都沉默 |

所以没有判官的部署，在 `decisions` 的默认值下不会因分数沉默；设 `ghost_chance = 1.0` 就能得到 `legacy` 那样的必然。`legacy` 不读 `ghost_chance`。

各种沉默写下的东西不同：

| Ghost | 回执（`read_at`） | ghost 计数 | `companion_decision_events` 里的行 |
|---|---|---|---|
| [离线](#engine-强制的-ghost) | 无 | 不动 | 无 |
| [goodwill](#因-goodwill-而-ghost) | 有 | 计入，原因为 `goodwill` | 无 |
| 按分数掷骰 | 有 | 计入 | `status = 'not_asked'`、`action = 'ghost'`，`inputs` 里有 `ghost_chance` 和 `ghost_roll` |
| `legacy`，有判官 | 有 | 计入 | 判官那一行 |
| `legacy`，没有判官 | 无 | 计入 | 无 |

掷过骰、最后得到回复的回合，行里同样有 `ghost_chance` 和 `ghost_roll: "reply"`（见 [llm-audit.zh.md](llm-audit.zh.md#pde-判官的-payload)）。

## 實例計算

### 例 1：明確的 ghost

`intrigue=0.1, patience=0.1, tension=0.5`，message_count=50，沒有近期 ghost。

```
score = (1−0.1)×0.4 + (1−0.1)×0.4 + 0.5×0.2
      = 0.36 + 0.36 + 0.10
      = 0.82
```

`0.82 > 0.65` → 这一轮**够格**。`decisions` 下要掷骰：`ghost_chance = 0.3` 时十次里有三次沉默，默认值下她照常回复。`legacy` 且没有判官时，它就是 ghost。

### 例 2：被冷靜期擋下

好感度与例 1 相同，但 `last_ghost = 30 分钟前`。冷静期规则（规则 3）在阈值检查之前命中 → 不够格，不掷骰 → **Reply**。

### 例 3：高分但被 post-ghost 保護擋下

`intrigue=0.05, patience=0.05, tension=0.0`，last_ghost 在 2 小時前。ghost_streak=1。

```
score = (1−0.05)×0.4 + (1−0.05)×0.4 + 0×0.2
      = 0.38 + 0.38 + 0
      = 0.76
```

会话 ghost 过（`last_ghost_at` 已写入）→ 阈值为 `0.85`。`0.76 ≤ 0.85` → 不够格，不掷骰 → **Reply**（但会是一句又短又干的回复：好感度仍然差，角色只是选择最低限度地参与，而不是消失）。

### 例 4：幼嫩的關係

`intrigue=0, patience=0, tension=1.0`，message_count=5。

`score = (1)×0.4 + (1)×0.4 + 1×0.2 = 1.0`——换作别的场合都够格。但 message_count<10（规则 1）→ **Reply**。一段关系最初的几条消息，从不会因分数而得不到回复，不管用户之前多难搞。

## 調參直覺

`decisions` 下：

- 因分数 ghost 太频繁 → 调低 `ghost_chance`。
- 从不因分数 ghost → 先看 `ghost_chance` 是否大于 `0`，再检查 LLM 好感度评估有没有真的在差的回合里把 `patience` 往下推，并在之后 bond [窗口](affinity-model.zh.md#窗口)收口时把 `intrigue` 往下推。默认值假设评估器在正常工作，会推动这些指标。
- 被 ghost 的多半是新关系 → 它们静息时的分数就够格（见[上文](#掷骰)），调低 `ghost_chance`。

`legacy` 不读 `ghost_chance`。在那里 ghost 太频繁 → 设 `ghosting = false`，或改用 `decisions`。

两种 `mode` 下，`ghosting = false` 都会停掉本页的所有 ghost，包括离线 ghost 和 goodwill ghost。阈值和权重是 `ghost.rs` 里的常量。

## engine 强制的 ghost

角色的离线类生活事件进行期间（`away_from_phone`、`busy`、`in_battle`、`napping`、两个聚会、`having_sex`、女性角色的 `out_shopping`、`bail_out` 被拒绝之后的 `taken_away`，或存量的分开 `taking_space`；见 [events 路由](api-reference.zh.md#post-v2compsessionsession_idevents)、[被捕](life-events-needs.zh.md#被捕)和[提出分开的存量数据](life-events-needs.zh.md#选择存在哪)），她任何一个 session 里的每一轮 1:1 文字消息都会被 ghost，不经过判官，也不经过上面的打分。本页的其他规则都不适用于它：它不计入 `ghost_streak`，不写 `last_ghost_at`，也不会抬高之后各轮的阈值。它和任何一次 ghost 一样，以同样的三帧收尾。她夜里的睡眠不在其中：她睡着时发来的消息会把她叫醒，这一轮走正常路径（见 [effects 路由的 `sleep`](api-reference.zh.md#get-v2compsessionsession_ideffects)）。

- 用户那一行和其他被 ghost 的行一样标记为已 ghost，但没有回执（`read_at` 不出现）：她没有看到它，角色解释之后它依然没有回执。
- 文字轮次仍可能因 [goodwill](affinity-model.zh.md#goodwill) 得到回复：goodwill 高于 `0` 时，engine 掷一次，以 `0.5 × goodwill` 的概率放行这一轮。放行的轮次走正常路径，不再按分数掷骰；只有 `legacy` 的判官，或代替它的规则引擎，还可能把它 ghost。她的离线事件仍在她的上下文里，所以她是以正在忙的口吻回复。它在决策审计里的行记下 `goodwill_roll: "offline_reply"`。
- 带用户动作的轮次是例外。动作（送礼、打赏、亲吻这类）在语义上是线下互动，用不着手机，所以这一轮走正常路径并得到回复。带 `image.force = true` 的轮次也一样：强制出图的轮次永远是 `reply_image`。
- 离线类种类只在允许 ghost 的地方才会抽到。`ghosting` 开关（见 [model-config.zh.md](model-config.zh.md)）关闭（`ghosting = false`）时一个也抽不到，已经在进行的一段也不再让轮次沉默，companion 不会沉默。用户消息不足 10 条的会话（`ghost_permitted` 守的就是这个下限，见上面的规则 1）里也抽不到。调用方完全不想要它们，就在 events 路由的 `kinds` 里不写。
- `busy`、`in_battle` 和女性角色的 `out_shopping` 在 intimacy 档 2 及以上会用一条消息讲出来；这条消息不会结束沉默，也不算解释。

这段时间结束后，在被 ghost 过的会话里，角色会在她的下一条消息里解释这件事：回复、`/open` 开场白或事件消息都可以。解释会说出是什么让她联系不上：她小睡了一会儿、在忙、在打一场硬仗、在逛街、在兄弟或姐妹的聚会上、在做爱，或没看手机，对方那时发来的消息她现在才看到。存量的分开结束后，在那次选择所在的会话里，哪怕用户在分开期间什么都没发，她也会把归来标出来；在她的其他会话里，只有被 ghost 过消息的才会标，和任何离线类一样。她在那里写过一条带文字的消息之后，这件事就了结了；只有图的回复不算。

## 因 goodwill 而 ghost

会话的 [goodwill](affinity-model.zh.md#goodwill) 低于 `0` 时，一轮 1:1 文字消息可能在判官之前就被 ghost，不经过上面的打分：概率为 `0.3 × (−goodwill)`，由 engine 掷。只有同时满足下面每一条的轮次才掷：

- 不带用户动作，也不带 `image.force = true`；
- `ghosting` 开关打开，且这一轮不在[约会](activities.zh.md)里；
- 这一轮她不欠回复：它不是在回答她待答的请求（用文字回答生活选择），也不是要讲一段离线、一次分开的结束、一场虚惊或刚结束的约会的那一轮；
- goodwill 没有刚刚让它越过 engine 强制的 ghost（见[上文](#engine-强制的-ghost)）；
- `ghost_permitted` 通过：[四层保护](#四層保護)的规则 1–3 对它同样有效。

和 engine 强制的 ghost 不同，这一次是她自己的选择，所以和因分数的 ghost 一样记账：

- 用户那一行标记为已 ghost，并带回执（写入 `read_at`）：她看到了，选择不回。
- `record_ghost` 计入它：`ghost_streak` 和 `total_ghosts` 加一，写入 `last_ghost_at`，所以之后冷静期、不连续第三次和升高的阈值都生效，对因分数的 ghost 和对它都一样。它那一行 `ghost` 事件的 `context` 是 `{"cause": "goodwill"}`；其他 ghost 是 `{}`。
- 没有判官运行：这一轮就是 ghost 的三帧，没有 `reasoning` 帧，也没有 `body_state` 帧，不写决策行。goodwill 本身不动。

它排在分数之前：只有它放过的回合，才会按 `ghost_chance` 掷骰。

## Ghost 不是甚麼

- **不是** 错误响应。HTTP 路由仍返 200。由于引擎采用 SSE 流式传输，ghost 轮以三帧收尾后关闭流：`meta(action_type=ghost, model=null)` → `done(usage=null, generation_id=null)` → `final`。不会发出 `delta` 帧，也不会调用聊天模型。因分数的 ghost 前面可能有一个 `body_state` 帧；`legacy` 判官提出的 ghost 前面还可能有 `reasoning` 帧。
- **不是** LLM 调用失败。`decisions` 下决策是纯 Rust，配没配判官都不为此问 LLM。`legacy` 下配了判官就由它提出动作，但 `ghost_permitted` 仍会否决硬安全规则不允许的 ghost。两种 `mode` 下，`ghosting` 开关关掉之后，每一个 ghost 都会变成回复——见 [model-config.zh.md](model-config.zh.md#字段)。带用户动作的轮次永远不会 ghost：它不掷骰，`legacy` 判官的 `ghost` 判定会改为 `reply_text`，拒绝（如有）在回复里演出来。[约会](activities.zh.md)里的轮次也不会：她和用户在一起。
- **不是** 回合沉默的唯一成因。回复文本解析为空是另一条路径：模型返回了空补全，或 `apply_output_regex` 把一条纯 artifact 的回复剥到一无所剩（那里的 fail-safe 是刻意移除的）。这种回合照常落一行内容为空的助手回复行，在线上表现为 `done(ghost_fallback=true)`、`metadata.fallback_reason` 为 `empty_completion` 或 `regex_strip`，并且 **不动** `ghost_streak` / `total_ghosts` / `last_ghost_at`——人格没有做任何决定，只是这条回复回来就是空的。唯一的例外：承诺出图的轮次（`reply_text_image`）在这两条路径上都**不打标**。它的文本半边为空意味着这是一条纯图片回复——用户真正收到的载荷是尾随的 `image_request`——所以它上报 `ghost_fallback=false`、不落 `fallback_reason`，并按一条正常回复处理（也就是说，它**会**重置 `ghost_streak`）。群聊轮次是另一种：导演没有点到的成员保持沉默，这不会动任何 ghost 计数（见 [group-chat.zh.md](group-chat.zh.md#群从不做的事)）。
- **不是** 永遠沉默。`patience` 是派生端点（4.0）：判官读到非冷淡回合它立刻回升，高 bond 也会在缺席期托住它；时间衰减另会软化 `tension`。最终人格会回应下一条消息。

## 源碼

- `crates/eros-engine-core/src/ghost.rs`——score + ghost_permitted + decide
- `crates/eros-engine-server/src/pipeline/stream.rs::run_stream`——其中的 `ActionType::Ghost` 分支：标记该行并记录 ghost，不构建 chat 请求
- `crates/eros-engine-store/src/affinity.rs::record_ghost`——持久化（增加 streak、total_ghosts、last_ghost_at），并插入一行 `event_type='ghost'`、增量全零的 `companion_affinity_events` 事件，给了原因时带 `context.cause`
- `crates/eros-engine-core/src/goodwill.rs`——`replies_offline` 和 `ghosts`，文字轮次上的两种 goodwill 掷骰
- `crates/eros-engine-server/src/pipeline/stream.rs`——`score_ghost`（按 `ghost_chance` 掷骰）与 `with_ghost_roll`（审计行里留下的掷骰结果）
- `crates/eros-engine-server/src/pipeline/stream.rs::run_stream`——判官之前的 goodwill 掷骰：离线时的回复，以及因 goodwill 而 ghost（`goodwill_ghost`、`owes_reply`、`record_goodwill_ghost`）
- `crates/eros-engine-server/src/pipeline/stream.rs::run_stream`——判官之前的 offline 分支：把该行标记为已 ghost，发出 ghost 帧，既不调用判官也不调用 `record_ghost`
- `crates/eros-engine-store/src/events.rs::EventRepo`——`current`（某一轮自己那一行当时在进行的事件）、`unexplained_offline`（被 ghost 的那段时间是否还没被解释）与 `unresolved_scare`（会话里讲过的一场虚惊是否还没交代结果）
- `crates/eros-engine-store/src/chat.rs::mark_user_message_ghosted`——把用户行的 `chat_messages.ghost_decision` 置为 true，让重放能把 ghost 结局和还在生成中的回合区分开
