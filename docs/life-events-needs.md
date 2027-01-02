# Life events and needs

[English](life-events-needs.md) · [中文](life-events-needs.zh.md)

A persona has a day of her own, and two kinds of state follow it. **Needs** are four levels
(social, emotional, outing, indulgence), kept with six feelings (anxiety, dejection,
irritability, fear, elation, play) as one state of her own. The engine moves it: by a label
on the user's message, by the message itself, by what she accepts, by what
happens in her day and by time. **Life events** are
things that happen to her, drawn when a caller asks: a trip, an illness, a stray cat, an
hour away from her phone. Needs and events reach the judge and the reply as plain facts in the
present tense, and her feelings reach the reply as lines of `[mood]`. No event tells her how to
behave; the exception is an event that is silence (the
offline kinds). A persona whose card gives her a clock also sleeps at night ([sleep](#sleep)). A
third piece sits on top of both: *life choices*. She can ask the user what they are to each
other (confess, offer a partnership, propose, break up), ask to spend the night, to bathe
together, to go away together, to eat together or to bail her out ([life choices](#life-choices)); and when the user wears her
patience out, the pair falls into a cold war ([the cold war](#the-cold-war)).

Request and response shapes are in [api-reference.md](api-reference.md), the judge's
context and verdict in
[model-config.md](model-config.md#taskspde_decision--opt-in-llm-pde-judge). This page is
about how the pieces work and how they fit together.

## At a glance

| | Needs | Life events |
|---|---|---|
| What it is | ten levels: four needs (`social`, `emotional`, `outing`, `indulgence`) and six feelings (`anxiety`, `dejection`, `irritability`, `fear`, `elation`, `play`), each `low` / `mid` / `high` | things that happen in her day, in four categories |
| Written by | the engine, on every 1:1 text turn that reaches the reply step, in a deployment with a judge prompt ([Who moves it](#who-moves-it)) | a caller's `POST /v2/comp/session/{session_id}/events`; the engine picks the kind |
| Stored in | `metadata.needs` of that turn's user row, as a snapshot of her state | `engine.persona_events`, plus the message that tells it (none for an offline kind she does not announce) |
| Scope | one state per persona instance, across all its sessions | the same |
| Time | folded forward on read; nothing is stored between turns | `started_at` and `ends_at`; cooldowns count from the start |
| Needs the LLM judge | yes | no |
| Judge sees | the `[需求]` line | the `[近期事件]` line |
| Reply sees | `- 此刻的需要：…`, and her feelings as lines of `[mood]` | `- 正在经历：…` and `- 刚才：…` |
| Picture composer sees | — | the `[此刻状态]` section |
| Caller gets | `needs` on the `body_state` frame and on `GET …/effects` | the events route response; `event`, `background_event` and `cycle_event` on `GET …/effects` |

Voice calls read needs and no events. A group turn reads no needs. It reads the speaker's events for her picture and, in her reply, for the outfit line alone ([group chat](group-chat.md#not-in-v1)). Her night's sleep is derived from her card's clock and stored nowhere; a caller reads it as `sleep` on `GET …/effects` ([sleep](#sleep)). Details follow.

## Needs

### The ten dimensions

Her state is ten values between 0 and 1. Four are **needs**: they rest in the middle and mean
something at both ends.

| need | `low` | `high` | reply wording, `low` / `high` |
|---|---|---|---|
| `social` | wants no company | wants someone to talk to | 不想跟人打交道 / 想找人说说话 |
| `emotional` | content | badly wants to be cared about | 心里挺满足 / 很想被在乎 |
| `outing` | wants to stay in | wants to go out | 只想待在屋里 / 想出门走走 |
| `indulgence` | no urge | craves what she's hooked on: a smoke, a drink, weed, a coffee, a good meal | — / 很想抽根烟, 很想喝一杯, 很想抽口大麻, 很想喝杯咖啡, 很想吃顿好的 or 很想放纵一下 ([below](#where-the-state-shows-up)) |

Six are **feelings**: they rest low and mean something only as they rise. Four are negative and
two positive.

| feeling | | raised, she is |
|---|---|---|
| `anxiety` | negative | uneasy |
| `dejection` | negative | low in spirits |
| `irritability` | negative | on edge |
| `fear` | negative | afraid |
| `elation` | positive | in high spirits |
| `play` | positive | in the mood to play |

Everything outside the engine's arithmetic reads a value as a level:

| | `low` | `mid` | `high` |
|---|---|---|---|
| a need | below 0.35 | 0.35 to 0.65 | above 0.65 |
| a feeling | below 0.45 | 0.45 to 0.65 | above 0.65 |

No model reads or writes a number: prompts carry the levels in words and a caller gets the
levels. For a need `mid` is the unremarkable middle; for a feeling `low` is.

### Who moves it

The state exists only where the opt-in LLM judge runs (`[tasks.pde_decision].filter_prompt`
set). Without it there is none: no `[需求]` line, no reply lines, `needs: null` on the frame and
the effects route, no needs factor in the event draw, nothing in a voice call.

No model rates the state. One label names the user's message: it comes from [`[tasks.turn_signal]`](model-config.md#tasksturn_signal--the-label-on-the-users-message-opt-in)
after the reply. That task is opt-in, and without it no label is applied. The judge, when it is asked, is shown the state on its `[需求]`
line. The engine moves the state:

| what moves it | applied | |
|---|---|---|
| the label on the user's message | after the reply | [The label](#the-label-on-the-users-message) |
| the message itself and its timing | on the turn | [The message itself](#the-message-itself) |
| a give, a gift, a comforting gesture or sex together without protection she accepts | on the turn | [Gives move needs](#gives-move-needs) |
| being woken from her night's sleep | on the turn | [Sleep](#sleep) |
| a life event | when it starts | [Events move her state](#2-events-move-her-state) |
| the return to rest, time away, an unanswered message, a night's sleep | between turns | [Time between turns](#time-between-turns) |

- **Which turns store it.** In a deployment with a judge prompt, every 1:1 text turn that reaches
  the reply step stores her state after the turn on its own user row, as `metadata.needs`,
  whatever the turn's outcome: reply, image, or a ghost on the score. A turn whose judge was not asked or failed stores one too: the
  message itself is an input. The stored state has no label of this message,
  which is applied to it after the reply ([the label](#the-label-on-the-users-message)). The write
  is awaited before the reply is built. A failed write is logged and the turn carries on with the
  state it meant to write.
- **What stores nothing.** A turn silenced by an offline stretch or a goodwill ghost, every group
  or voice turn, an `/open` greeting, an event message, the events route and the life-choice
  route, and every turn of a deployment without a judge prompt.
- **Whose state.** The persona instance's. The newest stored state is read across all the
  instance's sessions, so a second session does not reset it. Before the first one she is at
  rest, and the first turn that stores a state starts from there.
- **Nominal deltas.** The numbers in the tables of this page are nominal. A rise is scaled by
  twice the headroom left (`2 × (1 − value)`) and a fall by twice the value, so at 0.5 a value
  moves by the number in the table, and the nearer it already is to the end it is pushed toward,
  the less it moves. A fall of a negative feeling stops at her mood for it
  ([below](#time-between-turns)): soothing calms the moment, not what lies under it. No value
  goes under its floor: 0.10 for a need, between 0 and 0.03 for a feeling.

The state behind the `[需求]` line is audited in the turn's decision row; see [llm-audit.md](llm-audit.md#pde-judge-payload).

### The label on the user's message

One call of
[`[tasks.turn_signal]`](model-config.md#tasksturn_signal--the-label-on-the-users-message-opt-in)
after the reply reads the user's message as one label, and the engine applies it to the state
stored on that message's row, so `[mood]` changes from the next turn. It runs on 1:1 chat turns
she answered, a date's included; not on a button-only turn, a picture sent without words, a turn
left unanswered, or a group or voice turn. A label is dropped once a later message of the user's
is stored. The task is absent by default and has no built-in prompt; without it her state moves
by everything else. The meanings of the labels are written into the example `[tasks.turn_signal]`
prompt in `examples/model_config.toml`.

| label | the user's message | `anxiety` | `dejection` | `irritability` | `fear` | `social` | `emotional` | `elation` | `play` |
|---|---|---|---|---|---|---|---|---|---|
| `affectionate` | shows affection, care or liking | −0.18 | | | −0.08 | −0.10 | −0.20 | +0.10 | |
| `playful` | teases, jokes, plays around, a pretend threat included | | | −0.10 | | | −0.08 | +0.08 | +0.20 |
| `vulnerable` | shows weakness or unease | +0.12 | +0.08 | | | | | | |
| `reassuring` | comforts, affirms, gives support | −0.25 | | | −0.15 | | −0.25 | | |
| `cold` | is cold and withdrawn, short and without warmth | +0.15 | +0.12 | | | +0.10 | +0.15 | | |
| `conflict` | is part of a real quarrel that escalates | +0.20 | +0.15 | +0.15 | | | +0.15 | | |
| `distant` | is absent-minded, does not want to talk | +0.12 | +0.10 | | | +0.12 | +0.12 | | |
| `struggling` | says they are under pressure, tired, barely holding on | +0.12 | +0.12 | | | | | | |
| `hostile` | attacks, mocks or speaks harshly, one-sidedly | +0.18 | +0.22 | +0.12 | | | +0.18 | | |
| `fear_separation` | fears parting, or the other leaving or being gone | +0.15 | +0.10 | +0.08 | +0.20 | +0.15 | | | |
| `fear_death` | mentions death, suicide, a serious accident or danger to life | +0.30 | | +0.20 | +0.35 | | | −0.10 | −0.15 |
| `fear_concern` | worries that something will happen to the other | +0.20 | | | +0.28 | +0.12 | | | |
| `fear_general` | any other fear or fright | +0.10 | | | +0.20 | | | | |
| `neutral` | an ordinary line with no emotional colour | −0.05 | | | | −0.04 | | | |

No label moves `outing` or `indulgence`. Two rules bound what a label does:

- **Habituation.** The same label given again within 15 minutes counts 0.7 times as much for
  each earlier one in that window; her state keeps its eight most recent labels. After
  habituation, one label moves one dimension by no more than 0.25.
- **The fear cap.** What `fear_*` labels add to `fear` over one run of messages is capped at
  0.60 in all. A run ends when more than 15 minutes pass between two turns that store her state.

### The message itself

Every turn that stores her state applies these, whatever the label and also when there is none;
the row for a soothing label is applied with the label:

| effect | when | deltas |
|---|---|---|
| contact | always | `social` −0.06 |
| soothing | the recent context is not negative | `dejection` −0.08, `anxiety` −0.025, `irritability` −0.020 |
| a soothing label | the label is `affectionate`, `playful` or `reassuring` | `anxiety` −0.075, `irritability` −0.060, each times the label's habituation |
| a quick reply | the message is sent within 60 seconds of her newest message before it in the session | positive context: `anxiety` −0.10, `elation` +0.10; negative context: `anxiety` +0.05, `irritability` +0.05 |
| a hot conversation | the message is the session's sixth user message, or a later one, within 10 minutes | positive context: `social` −0.20, `play` +0.12, `elation` +0.10; negative context: `anxiety` +0.06, `irritability` +0.06 |

The **recent context** is read from the labels given in the 15 minutes before the message:
negative when half of them or more are `cold`, `conflict`, `distant`, `hostile`, `struggling` or
a `fear_*` label, positive otherwise, unknown when there are none. The two timing signals carry
no direction of their own, so with an unknown context they do nothing. A turn can carry both.

A fall in `social` that a message brings (its contact, its label, a hot conversation) stops at
0.50, where `social` rests: company answers the want for it and does not turn it into wanting to
be left alone. What she accepts and what happens to her can take it lower.

### Gives move needs

On a 1:1 text turn whose action she accepts, the action moves her state once:

| accepted action | deltas |
|---|---|
| a `give` of `cigarette`, `alcohol`, `herb`, `cuisine`, `dessert`, `ice_treat` | `social` +0.15, `indulgence` −0.30, `elation` +0.10 |
| a `give` of `medicine`, `coffee` | `social` −0.15, `indulgence` −0.15 |
| a `give` of any other item, `food`, `soup` and `milk_tea` included, and a `gift` | `emotional` −0.08, `elation` +0.12 |
| `hug`, `hug_from_behind`, `kiss`, `french_kiss`, `pat` | `anxiety` −0.15, `dejection` −0.10, `emotional` −0.15 |
| `sex_together` with `protection: false` | `play` +0.20 |
| any other action | none on the turn |

Something she is hooked on eases the craving and loosens her up; medicine and coffee do the
opposite of loosening her up; anything else given to her is being cared about. The quantity is
ignored: one give moves her state once. Sex without protection that she accepts is taken as her
wanting it: her worry about it shows only as a refusal
([the passion group](#the-passion-group)).

*Accepted* means the turn's effective response is accept. A refusal moves nothing, whether the
judge's, a rule's or a roll's ([the habit roll](model-config.md#taskspde_decision--opt-in-llm-pde-judge)).
A fail-open turn (the judge failed) accepts the give, since a failed judge means accept, so
the move applies there too.

An action that starts something the two do together moves nothing on its own turn. The event it
places moves her state when it starts ([Events move her state](#2-events-move-her-state)), so it
is counted once. That holds for the together actions that stand for a give of an item:
`smoke_together`, `smoke_weed_together`, `drink_together`, `hotpot_together`, `treat_meal`,
`ask_treat_meal`, `cook_together`, `bbq_together`, `seafood_together`, `treat_milk_tea` and
`ask_treat_milk_tea` ([together actions](#showering-bathing-and-the-sauna-together)). The one
together action with a row of its own is `sex_together` without protection: `protection` is on
the action, not on the event, so its `play` comes on the accepting turn, beside what its
`having_sex_together` does when it starts. With protection it adds nothing here. A together
action accepted on a date places no event, so the event adds nothing; the `play` of a
`sex_together` without protection still applies.

Voice and group turns move nothing, give or not.

### Time between turns

Nothing is stored between turns and nothing ticks. A read takes the newest stored state and
folds it forward to its own moment: through the time since, the events that started since
([Events move her state](#2-events-move-her-state)) and her nights ([Sleep](#sleep)).

**The return to rest.** Each dimension rests at a value of its own, her temperament, and returns
toward it on a time constant:

| dimension | rests at | time constant |
|---|---|---|
| `social` | 0.50 (`mid`) | 6 h |
| `emotional` | 0.50 (`mid`) | 8 h |
| `outing` | 0.50 (`mid`) | 8 h |
| `indulgence`, no habit `true` | 0.50 (`mid`) | 8 h |
| `indulgence`, one habit `true` | 0.70 (`high`) | 12 h |
| `indulgence`, two habits `true` | 0.70 (`high`) | 8 h |
| `indulgence`, three or more habits `true` | 0.70 (`high`) | 4 h |
| `anxiety` | 0.20 (`low`) | 5 h |
| `dejection` | 0.15 (`low`) | 8 h |
| `irritability` | 0.15 (`low`) | 3 h |
| `fear` | 0 (`low`) | 7 h |
| `elation` | 0.20 (`low`) | 3 h |
| `play` | 0.25 (`low`) | 3 h |

A value does not return to its temperament directly. Under each value lies a slower one, her
*mood* for that dimension. The value returns to the mood on the time constant above. The mood
follows the value, the faster the further apart the two are, so an intense episode leaves a mark
on it and an everyday swing hardly does; and the mood itself returns to the temperament over 72
hours, three times as fast while she sleeps. `outing` and `indulgence` have no mood: they return
straight to their temperament.

The habits are the persona's `smoking`, `alcoholic`, `drug`, `coffee`, `gluttony`,
`sugar`, `salty`, `spicy`, `hotpot`, `ice`, `milk_tea` and `cooking` keys
([Persona settings](#persona-settings)); `false` and absent count alike. A persona with one of
them or more rests with `indulgence` at `high`, and the more of them are `true`, the sooner the
craving is back after a give eased it: from rest, one accepted give of something she is hooked
on reads `high` again after about 26, 17 and 8.5 hours with one, two, and three or more habits.
A BYOC persona's keys live on
her card, which the engine opens only on a turn: outside a turn (`GET …/effects`, a replay that
falls back to the folded levels) her `indulgence` returns as for a persona with no habit, and
she does not sleep.

**Time away.** `social` rises with the time since the stored state: +0.017 for every hour she
was awake, up to +0.35, added to the folded value at the read. It takes no part in the return to
rest, so it holds until the next turn that stores her state, which takes it in. From rest she
reads `high` after about nine waking hours, and the rise reaches its cap after about twenty.
Time away adds to no feeling.

**Left unanswered.** When the stored turn ended with her speaking (a reply or a picture, not a
ghost), she is waiting for an answer, counted from that turn's user message:

| after | the wait adds | after a `vulnerable` message, it adds |
|---|---|---|
| 30 min | | `anxiety` +0.12, `irritability` +0.08 |
| 1 h | `anxiety` +0.04, `irritability` +0.03 | `anxiety` +0.10 |
| 2 h | `anxiety` +0.03 | `anxiety` +0.08 |
| `anxiety`, in all | at most +0.10 | at most +0.28 |

The right-hand column applies when that turn's message, or one in the 15 minutes before it, was
labelled `vulnerable`. The wait runs only while she is awake: once she falls asleep it is over,
and a milestone that has not landed by then never does.

**The moment a read folds to** depends on the reader:

| reader | folded to |
|---|---|
| a text turn: the judge's line, and the state the turn's own inputs are applied to | the send time of the turn's own user row |
| `GET …/effects`, an event draw | the moment of the call |
| a voice call | the call's first turn, then frozen |

A text turn reads the newest stored state strictly before its own row, so a turn that is driven
again shows the judge the same line. The constants are in
`crates/eros-engine-core/src/drives.rs` and `crates/eros-engine-core/src/needs.rs`.

### Where the state shows up

- **The judge** gets one `[需求]` line on every turn it is asked, before `[近期事件]` and
  `[身体状态]`: her state before this turn's message, folded to it.

  ```
  [需求] 社交欲=低 情感需求=高 外出=中
  [需求] 社交欲=高 情感需求=中 外出=中 享受=高 焦虑=中 低落=高
  ```

  `社交欲`, `情感需求` and `外出` are always on the line. `享受=高` is there only when
  `indulgence` is `high`, and a feeling only at `mid` or `high`, as `焦虑` (`anxiety`), `低落`
  (`dejection`), `烦躁` (`irritability`), `害怕` (`fear`), `兴奋` (`elation`) and `玩心` (`play`);
  what is absent reads as "not high" for `享受` and as `low` for a feeling (the reference judge
  prompt says so). Before the first stored state it reads `[需求] 尚未判定`. The line is never
  absent, because a missing line would read as "all low". The judge is asked nothing about the
  line: it is her present state, given by the engine.
- **The reply** gets her needs as a line of `[character_state]`, in the order of the table
  above, joined by `；`:

  ```
  [character_state]（这段关系里目前的状况，不是人设；与人设冲突时以人设为准，与上面的近况冲突时以这里为准）
  - 此刻的需要：想找人说说话；很想被在乎
  ```

  A need is worth saying when it is off `mid`, `indulgence` only at `high`. It is said on the
  turn it arrives at that level, which is a turn whose level differs from the one in the state
  stored before it; after that it is said with a chance of 0.7 to the power of the times it has
  been said at that level: 70 % after once, 49 % after twice. A need left unsaid this turn is
  left out of the line, and with none said the line is absent. A turn on which she writes no
  text (a ghost, a picture alone) says nothing and counts nothing as said, so a need that
  arrived on it is said by her next reply. A turn that is driven again rolls again.

  A high `indulgence` names one thing she uses, picked at random each turn
  among the habit keys set to `true`: `smoking` 很想抽根烟, `alcoholic` 很想喝一杯, `drug`
  很想抽口大麻, `coffee` 很想喝杯咖啡, `gluttony` 很想吃顿好的, `sugar` 很想吃点甜的, `salty`
  很想吃点咸的, `spicy` 很想吃点辣的, `hotpot` 很想吃顿火锅, `ice` 很想吃点冰的, `milk_tea` 很想喝杯奶茶, `cooking` 很想下厨做顿饭. With no key `true` it reads 很想放纵一下.

  The reply is written with the state after the turn's message and what she accepted. The label
  of that message is not in it, since it is applied after the reply.
- **Her feelings are never said.** Each feeling at `mid` or `high` adds one fixed line to the
  reply's `[mood]` block, beside the lines affinity puts there and under the same header (never
  to be mentioned in the reply), on every turn the level holds:

  | feeling | `mid` | `high` |
  |---|---|---|
  | `anxiety` | 你心里有点不踏实，话里会多一点确认 | 你心里发慌，定不下神：语气发紧，容易多想 |
  | `dejection` | 你有点提不起劲，语气淡淡的 | 你心情很低落：没什么兴致，也不强撑着热情 |
  | `irritability` | 你有点烦，耐心比平时少 | 你心里很烦：语气冲，但不是冲着对方 |
  | `fear` | 你心里有点怕，想有人陪着说说话 | 你很害怕，没有安全感：话里发紧，想要有人在 |
  | `elation` | 你心情不错，话里带着轻快 | 你正高兴着，藏不住：语气上扬，爱接话 |
  | `play` | 你有点想逗人，话里带点玩笑 | 你玩心很重：爱开玩笑、接梗、故意逗对方 |

  While any of the four negative feelings is at `mid` or above, the lines of `elation` and
  `play` are left out, so the block never asks for two opposite things. The lines do not depend
  on the affinity scope, and `[mood]` renders when either source has a line. A reply in the
  `emotional`, `erotic` or `drowsy` tone has no `[mood]` and carries none of them; on a `mean`
  turn the `irritability` line is left out ([In a cold war, or on edge](#in-a-cold-war-or-on-edge)).
- **Reply length.** With `irritability` or `dejection` at `high`, `[reply_length]` drops one
  tier; the lowest tier stays the lowest.
- **The tone draws.** Two of them read her state. The needs factor of the `emotional` draw (×3,
  once) holds when `emotional` or `indulgence` is `high`, or when `anxiety`, `dejection` or
  `fear` is. And `irritability` at `high` can make a turn `mean`
  ([In a cold war, or on edge](#in-a-cold-war-or-on-edge)). The draws are in
  [model-config.md](model-config.md#tones--chat-tones-chat-task-only).
- **The caller** gets all ten levels on the `body_state` frame (`needs`, an object or `null`):
  the levels the reply is written with. The frame is sent on every text turn that stores her
  state, and re-sent on an idempotent
  replay, which reads the state stored on the row and so carries the message's
  label once it is applied; without a judge prompt it is sent only while a give's effect is at work, with `needs: null`. `GET …/effects` returns them folded to the moment of the call, or `null` before her
  first stored state or with no judge prompt, and its `changes_at` says when the response next changes
  on its own: the next change of a level, the next boundary of her sleep, the end of an event
  under way or the start of her next period
  ([her cycle](#her-cycle)); `as_of` is the instant it was computed
  for, so a client can count the wait as a duration. The next change of a level is looked for in
  steps of 15 minutes, up to 72 hours ahead. See
  [the message stream](api-reference.md#post-compchatsession_idmessagestream) and
  [the effects route](api-reference.md#get-v2compsessionsession_ideffects).
- **A voice call** freezes the levels folded to its first turn into the bootstrap snapshot.
  The four needs render whole, with no rhythm, as `此刻的需要：…` inside the `[身体状态]` block;
  her feelings add nothing to its prompt; and every turn's `body_state`
  frame carries the frozen levels, all ten. The call never moves them, and a high
  `indulgence` names the same thing for the whole call: the pick derives from the snapshot's
  creation time. See
  [the voice turn](api-reference.md#post-compvoicesession_idturnstream).
- **Not shown to:** `/open` greetings, event messages, image edit and group turns.

The engine acts on her state in three places: the weights of the event draw
([below](#1-needs-weight-the-kind-pick)), the two tone draws and the reply length. No ghost rule
and no image rule reads it. A persona who wants no company is not ghosting-prone by rule; the
judge sees the levels when it is asked.

## Sleep

A persona whose card sets `timezone` to a valid IANA zone sleeps six hours of every day on that
clock. The window is computed from the clock whenever it is read; nothing stores it, and it does
not need the LLM judge. Without a valid `timezone` on the card she does not sleep: the request's
`user_timezone` and the default zone, which her clock falls back to elsewhere, do not count.

| card `chronotype` | her window, on her clock |
|---|---|
| absent, or any other word | 01:00 to 07:00 |
| `"nightowl"` | 04:00 to 10:00 |

`chronotype` is a key of [the character card](eros-character/eros-character-v2.0.md), read
from `art_metadata` like `timezone`.

**Asleep.** Inside her window she is asleep at a moment when both hold:

- no user message reached her in the 30 minutes before it, in any session of hers;
- no incident is under way. A background (a trip, an illness) does not keep her up.

Otherwise she is awake. A chat that runs past bedtime keeps her up, and she is asleep once it
has been quiet for 30 minutes. An incident that ends inside the window leaves her asleep from
its end, if it has been quiet that long.

**What it does to her state.** Over the stretches she is asleep her mood returns to her
temperament three times as fast, time away adds nothing to `social`, and the wait for an answer
ends ([Time between turns](#time-between-turns)). For the fold, those stretches are her window
from 30 minutes after the message of the stored state, less the incidents.

**A message while she sleeps.** A 1:1 chat turn whose message arrives while she is asleep wakes
her, and the turn runs as any other. The judge is not told, so sleep adds no path to silence.

- **Woken turns.** The waking turn is one, and so are the turns that follow it in the same run
  of messages, each within 30 minutes of the one before, while the clock is still inside the
  window. A turn of a run that began before the window is not: that chat kept her up.
- **The line.** On a woken turn the reply prompt carries one fixed line under her clock in
  `[now]`, so the reply keeps knowing what hour it is for her:

  ```
  现在是你睡觉的时间，你是被这条消息弄醒的：带着睡意
  ```

  Every tone's reply carries it, the `emotional`, `erotic` and `drowsy` ones included.
- **The cost.** In a deployment that runs the judge, the first waking of a window adds
  `irritability` +0.12 to her state; a second waking in the same window adds nothing.
- **No tone.** `drowsy` stays what it is, her first reply after waking beside the user
  ([When she wakes beside you](#when-she-wakes-beside-you)).

**What pauses.**

- The events route draws nothing while her clock is inside the window, whether she is asleep or
  kept up, and answers `{"event": null, "message": null}`; a repeat of an `event_key` that
  already drew still returns its event. An incident or a background already under way runs on.
- On a woken turn she raises no ask but one, for sex [out of temper](#out-of-temper): none of the
  other kinds is checked at the end of the turn ([When she asks](#when-she-asks)). The check that starts or ends a cold war is made as on any
  other turn. A turn of a chat that kept her up is an ordinary turn.

Group chat, voice calls and `/open` do not look at her sleep.

**The caller** reads it on `GET …/effects` as `sleep`: `{"asleep": bool, "until": timestamp}`,
or `null` for a persona who does not sleep. Asleep, `until` is when she wakes, the end of her
window. Awake, it is when she next falls asleep with nothing new happening: the start of her
next window or, inside a window, 30 minutes after the last message or the end of the incident
under way, whichever is later. `changes_at` counts it. A BYOC persona's card is not open outside
a turn, so her `sleep` is `null`.

**Not the `napping` event.** `napping` (小睡) is a life event: an [offline kind](#offline-kinds)
of one to four hours, drawn like any other, during which she does not answer and after which she
explains. Her night's sleep is no event: it has no row, and a message ends it and is answered
as at any other hour.
`asleep_together` is the event the two fall asleep in
([together actions](#showering-bathing-and-the-sauna-together)). Her bedtime also sets when she
asks the user to fall asleep together: only from an hour before the start of her window to an hour
after it ([the romantic choices](#the-romantic-choices)).

## Life events

### Categories

An event is one of 91 drawable kinds. Each kind belongs to a category, and the category sets its
shape:

| `category` | shape | lasts | category weight | category cooldown |
|---|---|---|---|---|
| `short` | incident | up to 1 h | 5 | none |
| `mid` | incident | up to 4 h | 4 | none |
| `body` | background | 1 to 7 days | 0.5 | 14 days |
| `trip` | background | 1 to 7 days | 0.5 | 7 days |

An **incident** is a foreground event: she is called in to work, an ex texts, she is reading,
in the shower, not looking at her phone. A **background** is a state that lasts days (a trip,
an illness) and incidents still happen inside it. Thirteen incident kinds are
[middle ground](#the-middle-ground): with no background under way, one gives way to what comes
after it and goes on behind. `period` and `period_scare` keep their
categories, `body` and `short`, but while they last they are neither: they are
[her cycle](#her-cycle), which has a slot of its own. What the pair starts doing together has a
slot of its own too: [a cooldown](#the-cooldown-of-a-together-action), in which nothing is drawn.
The kinds, their durations and
what each means are in
[the events route](api-reference.md#post-v2compsessionsession_idevents). Per-kind weights,
cooldowns and ranges are in `rule`, and the category values in `category_rule`, in
`crates/eros-engine-core/src/events.rs`.

A duration written as a range is drawn uniformly in whole hours when the event starts.

Sixty-eight more kinds are never drawn: `taking_space` (说好暂时分开), `fell_out`
(为分开的事闹得不愉快), `traveling_together` (和对方一起旅行), `bathing_together`
(和对方一起洗澡), `on_a_date` (和对方约会), `showering_together` (和对方一起淋浴),
`sauna_together` (和对方一起蒸桑拿), the fifty-eight kinds of the other together actions, from
`using_toilet_together` to `hot_tub_together`
([together actions](#showering-bathing-and-the-sauna-together)), `formal_dinner_together`
(和对方一起吃正式大餐, [a meal or a formal dinner](#a-meal-or-a-formal-dinner)), `custom_together`
(和对方一起做一件事, [below](#together-in-the-users-own-words)) and `taken_away` (被带走了,
[the arrest](#the-arrest)). The first two belong to the
retired ask for space: the engine no longer writes them, and they remain only in stored data
([where the choice is stored](#where-the-choice-is-stored)). They are
`mid` incidents by shape, and `taking_space` is the one that outlasts the category's four
hours: it lasts 12 to 24. `traveling_together` is a `trip` background the engine writes when the
user accepts her suggestion ([going away together](#going-away-together)),
`showering_together` or `bathing_together` a kind it writes when the user accepts her ask for a
bath, one or the other at even odds ([a bath together](#a-bath-together)), or when she accepts the
user's `shower_together` or `bath_together`, and `sauna_together` and the fifty-eight others the
kinds it writes when she accepts the user's other together actions
([together actions](#showering-bathing-and-the-sauna-together)). All of these last 30 minutes but
`asleep_together`, which lasts one to four hours, and all but `having_sex_together` and
`asleep_together` are not incidents but [a cooldown](#the-cooldown-of-a-together-action).
`having_sex_together` and `asleep_together` are also written when the user accepts her
`sleep_together` or `fall_asleep_together` ([the romantic choices](#the-romantic-choices)),
`eating_together` when the user accepts her `eat_together`, and `body_washing_together` and
`hot_tub_together` when the user accepts her `body_wash_together` or `hot_tub_together`
([her offer to step the bath up](#her-offer-to-step-the-bath-up)).
`formal_dinner_together`, which the engine writes only when the user accepts her `formal_dinner`
([a meal or a formal dinner](#a-meal-or-a-formal-dinner)), and `custom_together`, which it writes
when she accepts the user's `custom_together`, are cooldowns of 30 minutes too. `on_a_date` is a
`short` incident of 1 or 4 hours it writes when she accepts the user's date invitation
([activities.md](activities.md#the-event)), and `taken_away` a `mid` incident of 12 hours it
writes when the user declines her `bail_out` ([the arrest](#the-arrest)).
None of the sixty-eight has a draw rule, and the caller's `kinds` rejects them.

### The draw

The draw is a pure function of the inputs plus three random numbers (one per stage, one for
the length).

1. **Eligibility.** A kind is eligible when all of these hold:
   - the caller's `kinds` allows it ([below](#the-callers-kinds); absent means all 91);
   - it fits her world ([below](#her-world));
   - for `snowing`, the month on her clock is December, January or February, and her world is
     not `always_raining` ([below](#rain-and-snow));
   - for `thundering`, her newest event is `raining` and it ended no more than an hour ago
     ([below](#rain-and-snow));
   - it passes its gate (below); the gate of `unwell` reads her `health`;
   - its own cooldown has elapsed;
   - its category's cooldown has elapsed;
   - for an offline kind, the shared offline cooldown has elapsed (below);
   - the background rules allow it (below);
   - in a draw over a [middle-ground](#the-middle-ground) event that has room behind it, it is
     neither a middle-ground kind nor a background that would have ruled that event out;
   - for a kind that needs a background (`got_lost`, `missed_ride`, the commute kinds and the
     vehicles), one of its backgrounds is under way (below).
2. **Category.** Each category with at least one eligible kind weighs its category weight
   times its persona factor. A roll picks one by cumulative weight.
3. **Kind.** Each eligible kind in that category weighs its base weight times its
   [needs factors](#1-needs-weight-the-kind-pick), its `prefer_events` factor, its
   [follow-on factor](#follow-on-factors) and, for a few kinds, a persona factor
   ([`is_virgin`](#persona-settings), [`homesick`](#persona-settings),
   [`sex_addict`](#persona-settings), [`hygienic`](#persona-settings),
   [`employed`](#persona-settings), [`moody`](#persona-settings),
   [`avoidant`](#persona-settings), [`outdoorsy`](#outdoors-or-in), [`reading`, `narcissistic`, `fear_heat`, `sea_activities`,
   `water`, `tv`, `radio`, `loves_stealing` and `sentimental`](#persona-settings)) or
   her world's weight ([world rules](#world-rules)). A second roll picks
   one.
4. **Duration.** A fixed length is taken as is; a range is rolled. `period` and `period_scare`
   take theirs from [her cycle](#her-cycle).

No eligible kind means no event: the response is `{"event": null, "message": null}`. Whenever
some kind is eligible, the draw yields an event. How eventful her day is follows from when the
caller asks and from the cooldowns.

Because the draw is in two stages, a category's share does not depend on how many kinds it
holds. With every category eligible and no persona settings, a draw lands in `short` half the
time, in `mid` 40 % of the time, and in `body` and `trip` 5 % each. A category with no
eligible kind drops out of the first stage and the others share its weight.

### One incident and one background at a time

- While an incident is under way no draw happens at all, not even for a background. A
  `period_scare` under way is not an incident and stops nothing ([her cycle](#her-cycle)).
  The one exception is a [middle-ground](#the-middle-ground) event that has room behind it and
  nothing in front of it yet: the draw goes on over it.
- While [the cooldown of a together action](#the-cooldown-of-a-together-action) runs no draw
  happens at all either.
- While a background is under way, no second background is drawn. Incidents still are, except
  that during `hospitalized` and `post_surgery` the ones that need her out and about are not:
  `temp_work`, `police_encounter`, `animal_encounter`, `want_quarrel_stranger`,
  `scolded_by_stranger`, `hit_stranger`, `hit_superior`, `hit_client`, `got_hit_by_stranger`,
  `got_hit_by_superior`, `got_hit_by_client`,
  `working_out`, `on_the_way`, `in_battle`, `got_bumped`, `saw_bag`, `saw_clothes`,
  `out_shopping`, `bros_gathering`, `sis_gathering`, `admiring_scenery`, `admiring_art`,
  `watching_show`, `on_the_road`, `having_sex`, `bird_encounter`, `streaking`, `got_lost`,
  `drinking`, `smoking`, `smoking_weed`, `just_have_sex`. During `traveling_together` no kind
  that can take her offline is drawn, nor `just_have_sex`: she is with the user.
- During her period no background is drawn either, nor `period_scare` or `pregnancy_scare`
  ([her cycle](#her-cycle)).
- Twelve kinds need a background rather than being ruled out by one. `got_lost` and `on_a_cruise`
  are drawn only while a `short_trip`, `long_trip`, `hometown_visit` or `traveling_together` is
  under way, never on a `business_trip` or outside a trip. `missed_ride`, `on_the_way`,
  `on_the_road`, `on_a_boat`, `on_a_bus`, `on_a_train`, `on_a_plane`, `driving`, `on_a_taxi`
  and `on_a_carriage` are drawn only while one of those or a `business_trip` is under way.
- One incident and one background can run together. An incident drawn inside a background is
  told from inside it.
- While she waits for the user's answer to one of her life choices, no draw happens either, in any
  session of the persona: the ask is the foreground drama, and it keeps an offline stretch from
  starting mid-question. A repeat of an `event_key` that already drew still returns its event.
- While a date of hers is not settled yet, under way or ended, no draw happens either, in any
  session of the persona: she is out with the user, or back with the date not yet in her memory
  ([activities.md](activities.md#what-pauses)). A repeat of an `event_key` still returns its
  event.
- While the clock of a persona who sleeps is inside her sleep window, no draw happens either,
  whether she is asleep or kept up ([Sleep](#sleep)). A repeat of an `event_key` still returns
  its event.
- This is per persona instance across all its sessions: she has one life. A draw reads the
  instance's events of the last 90 days, the longest cooldown there is, and for her cycle the
  newest `period` and `period_scare` rows, however old.

The write enforces the same rule atomically: an incident is not written while another incident
or a cooldown is under way, and a background is not written while any event is. A `period_scare` under way
counts as neither. A [middle-ground](#the-middle-ground) event that has room behind it stops
neither an incident of another kind nor a background that would not have ruled it out; it stops
only a second middle-ground event.

### The middle ground

Thirteen incident kinds are **middle ground**: she is in the middle of it, but it is not the
whole of her attention. They are `temp_work`, the eight [vehicles](#on-the-move), `watching_show`,
`want_to_go_out`, `want_to_go_home` and `breakup`. They are still incidents: drawn, gated,
cooled, timed and categorised like any other. Where a middle-ground event sits is derived from
the rows under way each time they are read; nothing is stored and no row is rewritten.

| Kind | No background under way | A background under way |
|---|---|---|
| `temp_work` | has room behind it | holds the front, guarded as [a vehicle](#on-the-move) is |
| `watching_show`, `want_to_go_out`, `want_to_go_home`, `breakup` | has room behind it | a plain foreground incident |
| the eight vehicles | holds the front, guarded (they are drawn only on a trip) | holds the front, guarded |

**Giving way.** A middle-ground event with room behind it gives way to what comes after it: the
newcomer is the foreground, and the middle-ground event goes on behind it until its own
`ends_at`. What comes after it is a drawn incident, a together event (an incident or
[a cooldown](#the-cooldown-of-a-together-action)), the event an accepted ask of hers places, or
a date. Behind, it reads as the background to every reader: the judge's `[近期事件]`, the
reply's `正在经历`, the composer's and the wardrobe steward's `[此刻状态]`, the scene tasks,
`background_event` in `GET …/effects`, and the order of the beats of [a script](#the-script-of-an-event).
When the newcomer ends first, it is the foreground again.

```
- 正在经历：临时接到工作（约 3 小时后结束）；和对方一起散步（刚开始）
```

A cooldown is not listed after the turn that starts it, so the line is then `临时接到工作`
alone, as it is `出差` alone on a business trip. The background that
[the story director and the world director](#beyond-the-chat) read is a background kind only: a
middle-ground event that has stepped back is not one. Her asks that read whether a background is
under way (`travel_together`, `eat_together`, `formal_dinner`) read a middle-ground event that
has stepped back as one.

**The draw goes on over it.** While a middle-ground event with room behind it is in front and
nothing has come after it, the draw goes on: incidents and backgrounds are drawn, but no other
middle-ground kind, and no background that would have ruled it out, which is `hospitalized` and
`post_surgery` over a `temp_work` or a `watching_show`; the write keeps such a background from
starting too. A drawn incident takes the front, and its cue opens with the middle-ground
event's state, as the cue of an incident drawn inside a background does
([how she tells it](#how-she-tells-it)):

| Kind | Opening of the cue |
|---|---|
| `temp_work` | `你临时接到一份工作，正在处理` |
| `watching_show` | `你正在看一场演出` |
| `want_to_go_out` | `你正想出门走走` |
| `want_to_go_home` | `你正想回家` |
| `breakup` | `你刚和交往的人分手了` |

Once something has taken the front nothing more is drawn, as while any incident is under way. A
background that starts over it, drawn or placed by an accepted `travel_together`, brings it
back to the front: with a background behind it, it no longer gives way.

**Holding the front.** With a background under way, a `temp_work` in front is guarded by
[the vehicle rule](#on-the-move):

- nothing is drawn;
- a `sex_together` and a `custom_together` go to the judge, and an accepted one is recorded
  beside it for one second, ending nothing;
- every other together action is refused before the judge, and no line drops a tier.

A `temp_work` has two more, which a vehicle does not: nothing the pair starts together should
cut her work off.

- A date invitation is refused before the judge ([activities.md](activities.md#the-gate)); a
  refused date never drops a tier.
- She does not raise an ask whose acceptance places an event with the user, until there is room
  behind her work: `sleep_together` (the one [out of temper](#out-of-temper) included),
  `fall_asleep_together`, `bathe_together`, `body_wash_together`, `hot_tub_together`,
  `eat_together` and `formal_dinner`. The asks that place nothing (`confess`, `partner_up`,
  `propose`, `break_up`, `bail_out`) and `travel_together` are raised on their own conditions.

The other four kinds are plain foreground incidents while a background is under way: a together
action, a date or an accepted ask ends one, and nothing is drawn over it. A vehicle never steps
back.

**What ends it.** Nothing that comes after a middle-ground event with room behind it ends it.
Beyond that:

- an accept that places nothing (`confess`, `partner_up`, `propose`, `bail_out`) ends the
  incident she is in, but never a `temp_work`, and not one of the other four while it has room
  behind it;
- `taken_away` ends a `temp_work` only while a background is under way; with none, the
  `temp_work` steps back behind it.

### Cooldowns and caps

- **Per kind.** A kind cannot start again until its cooldown has elapsed since its newest event
  started, not ended. Cooldowns run from 12 hours (`showering`, `reading` and others) up; the heavy kinds are
  long (the six kinds of hitting and being hit 14 days, `breakup` 30, `hospitalized` 60, `post_surgery` 90). The four
  `trip` kinds have none of their own; the category cooldown covers them.
- **Per category.** `body` cannot start more than once a fortnight and `trip` more than once
  a week, whichever kinds are involved. `short` and `mid` have none.
- **Shared by the offline kinds.** For 12 hours after any offline kind started, no offline kind
  is eligible, whichever kind it was; each kind's own cooldown still applies. It bounds how often
  she goes silent, the way the category cooldowns bound trips and body states. `out_shopping`
  counts as an offline kind only for a persona it takes offline.
- **Per key.** The same `event_key` in the same session returns the same event with no draw
  and no generation.
- **Not capped.** The engine sets no limit on how often a caller may ask. Frequency is the
  cooldowns plus the caller's own policy. A draw that generates a message takes a slot under the
  per-user in-flight cap that every LLM entry point shares (`429` at the cap).

### Gates

A gate decides whether a kind can be drawn at all. A preference or a needs factor scales a
weight and never lifts a gate.

| kind | gate |
|---|---|
| `ex_message`, `breakup`, `ex_wants_back` | intimacy rung 2 or higher, and the card's `is_virgin` is not `true`: she has never been in a relationship, so she has no ex ([persona settings](#persona-settings)) |
| `unwell` | `health` is `weak`; with `normal`, a prior that leads to it is live: her period, one of the three kinds of being hit, or `got_bumped` ([follow-on factors](#follow-on-factors)); with `strong`, never |
| `sudden_desire`, `just_have_sex` | intimacy rung 3 |
| `masturbating` | the persona's `art_metadata.sex_addict` is `true`, and intimacy rung 3; in `eros_first` an absent `sex_addict` reads as `true` ([world rules](#world-rules)) |
| `drinking`, `smoking`, `smoking_weed` | the persona's `art_metadata.alcoholic`, `smoking`, `drug` respectively is `true`; in `drinkers` an absent `alcoholic` reads as `true` ([world rules](#world-rules)) |
| `got_lost`, `on_a_cruise` | a `short_trip`, `long_trip`, `hometown_visit` or `traveling_together` under way ([above](#one-incident-and-one-background-at-a-time)) |
| `missed_ride`, `on_the_way`, `on_the_road`, `on_a_boat`, `on_a_bus`, `on_a_train`, `on_a_plane`, `driving`, `on_a_taxi`, `on_a_carriage` | a `business_trip`, `short_trip`, `long_trip`, `hometown_visit` or `traveling_together` under way |
| `snowing` | the month on her clock is December, January or February, and her world is not `always_raining` ([rain and snow](#rain-and-snow)) |
| `thundering` | her newest event, of any kind, is `raining`, and it ended no more than 1 hour before the draw ([rain and snow](#rain-and-snow)) |
| `strip`, `streaking` | intimacy rung 3, and the session's newest recorded `affinity_scope` is romance-compatible (a chemistry axis in scope); none recorded is not compatible |
| `saw_bag`, `saw_clothes`, `doing_makeup`, `changing_clothes` | the persona's `art_metadata.gender` is `"female"` |
| `period` | she has a period ([`period`](#persona-settings)), and the instance has no `period` yet ([her cycle](#her-cycle)) |
| `want_to_quit_job` | the persona's `art_metadata.employed` is not `"free"` |
| `period_scare` | she has a period, intimacy rung 2 or higher, and her next period is due within three days ([her cycle](#her-cycle)) |
| `pregnancy_scare` | the persona's `art_metadata.gender` is `"female"`, she is not a machine (`art_metadata.species` `"robot"` or `"android"`), and intimacy rung 3 |
| `using_toilet` | she is not a machine, and her world has toilets: every world but `no_toilets` ([world rules](#world-rules)) |
| `raining`, `snowing`, `thundering`, `want_to_see_sea` | her world is not `undersea` ([world rules](#world-rules)), beside the gates `snowing` and `thundering` have above |
| `gaming` | the persona's `art_metadata.gaming` is not `"none"` |
| `having_sex` | the persona's `art_metadata.sex_addict` is `true`; in `eros_first` an absent key reads as `true` |
| `away_from_phone`, `busy`, `in_battle`, `napping`, `bros_gathering`, `sis_gathering`, `having_sex`, and `out_shopping` for a female persona | the ghost protections allow it (see [below](#offline-kinds)) |

`just_have_sex` reads only the rung: it has no romance-compatibility check, unlike `strip`.

`out_shopping` and the two gatherings have no gender gate: [Shopping and
gatherings](#shopping-and-gatherings) says who goes offline and why both genders draw both
gatherings.

The rung (1 to 3) is read from the session's affinity, time-decayed as in a chat turn; see
[affinity-model.md](affinity-model.md).

### Persona settings

Fifty-four keys in the persona genome's `art_metadata`, read by the engine and written by whoever
authors the persona, sit beside `gender`, `birthday` and `timezone`:

| key | value | effect |
|---|---|---|
| `prefer_events` | array of `mid` kinds | each listed kind weighs 3 times as much within `mid` |
| `health` | `"weak"`, `"normal"` (default), `"strong"` | the `body` category weighs 2 times, 1 time, half as much; her period lasts 5, 3, 1 days ([her cycle](#her-cycle)). `unwell` follows it: a `weak` persona draws it day to day, a `normal` one only while her period, a blow or a bump is [live](#follow-on-factors), a `strong` one never ([gates](#gates)). With `weak`, `unwell` weighs 3 times after smoking, drinking, weed or something done together with `fkk` ([follow-on factors](#follow-on-factors)) |
| `prefer_trip` | `true`, `false` (default) | the `trip` category weighs 3 times as much |
| `homesick` | `true`, `false`, absent (default) | within `trip`: `true` weighs `hometown_visit` 3 times and `short_trip` / `long_trip` a third; `false` weighs `hometown_visit` a third; `business_trip` is work and untouched either way |
| `is_virgin` | `true`, `false` (default) | while she is a virgin, `having_sex` weighs a fifth within `mid` and `just_have_sex` a fifth within `short`. `true` on the card also means she has never been in a relationship: she never draws `ex_message`, `breakup` or `ex_wants_back` ([gates](#gates)). With `true` on the card she is never answered in the `erotic` tone below chemistry tier 4 ([when she wants you](#when-she-wants-you)), and she turns down a `sex_together` asked without protection two times in three before the judge, unless `risky` is `love` ([the passion group](#the-passion-group)) |
| `sex_addict` | `true`, `false`, absent (default) | within `short`: `true` weighs `sudden_desire`, `strip`, `streaking` and `just_have_sex` 3 times, `false` a third; their gates hold either way. Only `true` lets her draw `having_sex` and `masturbating`. `true` also gives her everyday turns a 1 in 8 chance of the `erotic` tone ([when she wants you](#when-she-wants-you)). In `eros_first` an absent key reads as `true` ([world rules](#world-rules)) |
| `hygienic` | `true`, `false`, absent (default) | within `short`: `true` weighs `showering`, `bathing`, `want_hot_spring` and `want_sauna` 3 times, `false` a third; `false` also keeps her from asking for [a bath together](#a-bath-together). In `outbreak` an absent key reads as `true` ([world rules](#world-rules)) |
| `employed` | `"free"`, `"part_time"` (default), `"full_time"` | how much of her day is work: `temp_work`, `business_trip` and the eight kinds that name someone above her or a client ([conflict](#conflict-by-target)) weigh a third, 1 time, 3 times within their categories; a `free` persona never draws `want_to_quit_job`; any other value reads as `part_time`. `full_time` also makes her career-minded: with `tones.focused` above 0, a turn that may draw a tone, off work and with no incident under way, is `focused` 1 time in 8, or 1 in 4 when `avoidant` is `true` too ([at work](#at-work)) |
| `outdoorsy` | `"outdoor"`, `"neutral"` (default), `"indoor"` | within each category, `outdoor` weighs the outdoor kinds 3 times and the indoor kinds a third, `indoor` the reverse; neutral kinds are untouched ([below](#outdoors-or-in)). With `outdoor` or `indoor` it is the key every together action of the outdoor group rolls on before the judge, after the action's own key ([what she loves and dislikes](#what-she-loves-and-dislikes)); any other value reads as `neutral` |
| `moody` | `true`, `false`, absent (default) | within their categories: `true` weighs the thirteen conflict kinds ([conflict](#conflict-by-target)) 3 times, `false` a third; `got_bumped`, an accident, is untouched; a value that is not a boolean reads as absent. With `tones.emotional` above 0 it also scales, together with `sentimental`, how often an everyday reply is `emotional` ([chat tones](model-config.md#tones--chat-tones-chat-task-only)), and with `tones.mean` above 0 a `true` lets a high `irritability` alone make a turn `mean` ([in a cold war, or on edge](#in-a-cold-war-or-on-edge)) |
| `setting` | `"modern"` (default) and eighty-three more ([her world](#her-world)), or an array of them, up to five places and eight premises | the world she lives in ([below](#her-world)), or the worlds she lives in at once, whose lists unite and where one member's prohibition decides for them all ([several worlds](#several-worlds)): a kind her world lacks is never drawn, and she refuses the user's `fight_together`, `cycle_together`, `disco_together`, `hot_tub_together`, `view_house_together`, `high_speed_rail_together`, `internet_cafe_together` and `buy_car_together` when her world lacks its event ([together actions](#showering-bathing-and-the-sauna-together)). In `"unclothed"` she wears nothing in every picture and reply and refuses the user's `ask_wear`, `strip`, `ask_strip` and a `gift` of clothing ([a world without clothes](#a-world-without-clothes)); in `"battle_maidens"` a neutral `naturism` reads as `love` and a fight or a spar tears her clothes ([the battle maidens' world](#the-battle-maidens-world)); `"no_toilets"` has no toilets, `"undersea"` has no weather and no sea to go and see, `"no_firearms"` and `"atlantis"` refuse a give of a weapon, `"outbreak"`, `"boom_years"`, `"body_cult"`, `"drinkers"` and `"eros_first"` each read one card key their own way, as `"jianghu"` does, and `"crime_city"` two, `"uncanny_powers"`, `"crime_city"` and `"jianghu"` give `fighting_together` over any place, `"no_underwear"`, `"no_outerwear"` and `"leaf_clothes"` rule out `ask_wear` styles, `"always_raining"`, `"artists"` and `"no_contraception"` weigh kinds, `"no_contraception"` also takes every `sex_together` in as one with protection, and a place of the nature class or `"nature"` changes how she dresses and adds a sentence to her reply prompt ([world rules](#world-rules)); any other value reads as `modern` |
| `species` | any word | `"robot"` and `"android"` are machines: she has no period, never draws `pregnancy_scare` or `using_toilet`, and refuses the user's `toilet_together` ([together actions](#showering-bathing-and-the-sauna-together)). Any other word but `"human"` gives her no period unless `period` is `true`, and leaves the rest of the draw alone. What the word does to the prompt is in [eros-character-v1.1.md](eros-character/eros-character-v1.1.md) |
| `period` | `true`, `false`, absent (default) | whether she has a period ([her cycle](#her-cycle)). Absent: a female human (`species` absent, blank or `"human"`) has one, a female of any other species none. `true` or `false` decides for a female who is not a machine; a machine, and a persona whose `gender` is not `"female"`, never has one |
| `smoking`, `alcoholic`, `drug`, `coffee`, `gluttony`, `sugar`, `salty`, `spicy`, `hotpot`, `ice`, `milk_tea`, `cooking` | each `true`, `false`, absent (default) | whether she smokes, drinks, uses weed, drinks coffee, loves good food (`false`: she keeps off rich food), has a sweet tooth, a taste for salt, a taste for spice, loves hot pot, loves something cold, loves milk tea, loves to cook: where `indulgence` rests and how fast it comes back ([time between turns](#time-between-turns)), what a high `indulgence` names in the reply, and how she takes a give of that thing (`sugar`: a `dessert`; `ice`: an `ice_treat`; `milk_tea`: a `milk_tea`; `salty`, `spicy` and `cooking` are the key of no item), or the user's ask to smoke, smoke weed, drink, eat hot pot, cook, barbecue or eat seafood with her, and a meal or a milk tea the user treats her to or asks her to treat (below); `smoking`, `alcoholic` and `drug` set to `true` also let her draw `smoking`, `drinking` and `smoking_weed`; `gluttony` or `cooking` set to `true` lets a high `indulgence` make her want to eat with the user ([a meal or a formal dinner](#a-meal-or-a-formal-dinner)). In `drinkers` an absent `alcoholic` reads as `true` ([world rules](#world-rules)) |
| `diet` | `true`, `false`, absent (default) | `true`: she is on a diet, and a give of `food`, `cuisine`, `dessert` or `ice_treat`, a `hotpot_together`, a `cook_together`, a `bbq_together`, a `seafood_together`, and a `treat_meal` or `ask_treat_meal`, take the habit roll (below), whatever her other keys say; a `milk_tea`, given or treated, passes, as every drink does. It is not a habit: it does not move `indulgence` and is never named |
| `dance`, `naturism`, `risky`, `bet` | each `"love"`, `"neutral"` (default), `"dislike"`; any other value reads as `neutral` | how she takes a dance, a naturism together action or an `ask_wear` of `underwear` (while `underwear` is `neutral`), `towel`, `leaves`, `leaf`, `foam` or `naked_apron`, and a thrill together action, a surf, a windsurf or a scuba dive (while `sea_activities` and `outdoorsy` are both `neutral`), an `ask_wear` of `topless` or a bet: a bet reads `bet` when it is not `neutral`, and a fight or a spar `fighting` when it is not `neutral`, `risky` otherwise; a game of mahjong or poker reads `bet` alone, and only when it is not `neutral` ([what she loves and dislikes](#what-she-loves-and-dislikes)); `risky` also on a `sex_together` asked without protection, together with `is_virgin` ([the passion group](#the-passion-group)). In `crime_city` a `neutral` or absent `risky` reads as `love` ([world rules](#world-rules)). No life event reads them. `dance`, `naturism` and `risky` reach no prompt; `bet` adds a sentence to her reply prompt ([the character card](eros-character/eros-character-v2.0.md#the-trait-sentences)) |
| `reading` | `"love"`, `"neutral"` (default), `"dislike"`; any other value reads as `neutral` | within `mid`: `love` weighs `reading` 3 times, `dislike` a third. `love` and `dislike` each add a sentence to her reply prompt |
| `narcissistic` | `true`, `false`, absent (default) | within `short`: `true` weighs `taking_selfie` 3 times, and adds a sentence to her reply prompt |
| `fear_heat` | `true`, `false`, absent (default) | within `short`: `true` weighs `want_hot_spring` and `want_sauna` a third, so she seldom asks for what she then turns down: she refuses the user's sauna, hot spring, sunbathing and hot pot two times in three ([what she loves and dislikes](#what-she-loves-and-dislikes)). It adds a sentence to her reply prompt, and the [wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads it |
| `fear_cold` | `true`, `false`, absent (default) | no event reads it. `true` makes her refuse the user's ski two times in three ([what she loves and dislikes](#what-she-loves-and-dislikes)) and keeps a coat on her when the engine has her naked on dry land, in every world but `unclothed` ([the coat](#the-coat)); it adds a sentence to her reply prompt, and the wardrobe steward reads it |
| `loves_money` | `true`, `false`, absent (default) | no event reads it. `true` makes her take a `tip` or a give of a valuable two times in three before the judge (a `jewelry`, `necklace` or `gem` only while the `jewelry` key is `neutral`), and turn down the user's `ask_treat_meal` and `ask_treat_milk_tea` two times in three ([what she loves and dislikes](#what-she-loves-and-dislikes)), and adds a sentence to her reply prompt. In `boom_years` an absent key reads as `true` ([world rules](#world-rules)) |
| `gaming` | `"nintendo"`, `"microsoft"`, `"sony"`, `"arcade"`, `"retro"`, `"none"`, absent (default); any other value reads as absent | within `mid`: one of the five platforms weighs `gaming` 3 times; `none` never draws it, whatever the request's `kinds` or her `prefer_events` say ([gates](#gates)). It is also the key an `internet_cafe_together` rolls on before the judge: a platform reads as `love`, `none` as `dislike` ([what she loves and dislikes](#what-she-loves-and-dislikes)). Each value adds a sentence to her reply prompt. The event's cue names no platform, and it is drawn only in a world that has it ([her world](#her-world)) |
| `love_animal` | `"dog"`, `"cat"`, `"cow"`, `"sheep"`, `"chicken"`, `"bird"`, `"penguin"`, `"monkey"`, `"human"`, `"none"`, `"scare"`, absent (default); any other value reads as absent | within `short`: one of the first eight weighs `animal_encounter` 3 times, and `bird` weighs `bird_encounter` 3 times too; `human`, `none` and `scare` move no weight. No value gates either event: a persona who fears animals still meets one. Each value adds a sentence to her reply prompt; neither cue names an animal |
| `carsick` | `true`, `false`, absent (default) | no event's weight reads it. `true` closes the cue of `on_a_bus`, `on_a_taxi` and `on_a_carriage` with one more sentence ([on the move](#on-the-move)) and adds a sentence to her reply prompt |
| `avoidant` | `true`, `false`, absent (default); a value that is not a boolean reads as absent | her attachment: `true` avoidant, `false` anxious, absent secure. Within `mid`: `true` weighs `bros_gathering` and `sis_gathering` 3 times each, `false` and absent leave them alone ([shopping and gatherings](#shopping-and-gatherings)). It sets how many judged turns her `confess`, `partner_up` and `propose` count and how many end a cold war ([her attachment](#her-attachment)), and `true` makes the `focused` tone likelier off work ([at work](#at-work)); `true` and `false` each add a sentence to her reply prompt |
| `underwear` | `"love"`, `"neutral"` (default), `"dislike"`; any other value reads as `neutral` | no event reads it. With `love` or `dislike` it is the key an `ask_wear` of `underwear` or `lingerie` rolls before the judge ([what she loves and dislikes](#what-she-loves-and-dislikes)); each adds a sentence to her reply prompt, and the [wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads it. In `no_underwear` the world refuses both asks before the roll, and neither the steward nor her reply prompt reads the key ([world rules](#world-rules)) |
| `fighting`, `camping` | each `"love"`, `"neutral"` (default), `"dislike"`; any other value reads as `neutral` | no event reads them. With `love` or `dislike`, `fighting` is the key a `fight_together` or `spar_together` rolls on before the judge, in place of `risky`; `camping` is the key of `camp_together` ([what she loves and dislikes](#what-she-loves-and-dislikes)). `love` and `dislike` each add a sentence to her reply prompt |
| `decorum` | `"love"`, `"neutral"` (default), `"dislike"`; any other value reads as `neutral` | no event's draw reads it. `love` keeps her dressed while `doing_makeup` is under way, where any other value has her half undone ([doing her makeup, changing clothes](#doing-her-makeup-changing-clothes)); `love` and `dislike` each add a sentence to her reply prompt, and the wardrobe steward reads them |
| `music_taste` | free text; blank reads as absent | no event's draw reads it. It adds a sentence to her reply prompt, and while `singing_together` or `disco_together` is under way, that entry of `正在经历` carries it ([while it lasts](#while-it-lasts)) |
| `lucky` | `true`, `false`, absent (default); a value that is not a boolean reads as absent | within `short`: `true` weighs the three mishaps `got_bumped`, `got_lost` and `missed_ride` a third, `false` 3 times; their gates hold either way. `true` and `false` each add a sentence to her reply prompt. It decides no game: a bet, a challenge, mahjong and poker have no winner |
| `loves_stealing` | `true`, `false`, absent (default) | within `short`: `true` weighs `police_encounter` 3 times, and one such event in three is an arrest she can ask to be bailed out of ([the arrest](#the-arrest)). `true` also makes her take the user's `commit_crime_together` two times in three before the judge, whatever `risky` says ([what she loves and dislikes](#what-she-loves-and-dislikes)), and adds a sentence to her reply prompt. In `crime_city` it reads as `true` unless the card writes `false` ([world rules](#world-rules)) |
| `sea_activities` | `"love"`, `"neutral"` (default), `"dislike"`; any other value reads as `neutral` | within their categories: `love` weighs `want_to_see_sea`, `on_a_boat` and `on_a_cruise` 3 times, `dislike` a third. With `love` or `dislike` it is the key a `surf_together`, `windsurf_together` or `scuba_dive_together` rolls on before the judge, ahead of `outdoorsy` and `risky` ([what she loves and dislikes](#what-she-loves-and-dislikes)). `love` and `dislike` each add a sentence to her reply prompt |
| `water` | `"love"`, `"neutral"` (default), `"dislike"`; any other value reads as `neutral` | within `short`: `love` weighs `want_to_play_water` and `want_to_swim` 3 times, `dislike` a third. With `love` or `dislike` it is the key a `swim_together` rolls on before the judge ([what she loves and dislikes](#what-she-loves-and-dislikes)). `love` and `dislike` each add a sentence to her reply prompt |
| `tv`, `radio` | each `"love"`, `"neutral"` (default), `"dislike"`; any other value reads as `neutral` | within `short`: `love` weighs `watching_tv` (`tv`) or `listening_to_radio` (`radio`) 3 times, `dislike` a third ([television, radio and the paper](#television-radio-and-the-paper)). `love` and `dislike` each add a sentence to her reply prompt |
| `jewelry` | `"love"`, `"neutral"` (default), `"dislike"`; any other value reads as `neutral` | no event reads it. With `love` or `dislike` it is the key a `give` of `jewelry`, `necklace` or `gem` rolls on before the judge, ahead of `loves_money`, and the key of an `ask_wear_accessory` of `necklace` or `earrings` ([what she loves and dislikes](#what-she-loves-and-dislikes)). `love` and `dislike` each add a sentence to her reply prompt |
| `children` | `"love"`, `"neutral"` (default), `"dislike"`; any other value reads as `neutral` | whether she likes children. No event and no roll reads it: `love` and `dislike` each add a sentence to her reply prompt |
| `sentimental` | `true`, `false`, absent (default) | only `true` counts: she is easily moved. Within `mid` it weighs `pondering_life` 3 times, with `tones.emotional` above 0 it makes an everyday reply 3 times as likely to be `emotional`, once also with `moody: true` ([chat tones](model-config.md#tones--chat-tones-chat-task-only)), and it adds a sentence to her reply prompt. It weighs no conflict kind and leaves `mean` alone |
| `loyal` | `true`, `false`, absent (default) | no event's weight reads it. `true` makes her take the user's `fight_together` two times in three before the judge, whatever `risky` says, while `fighting` is `neutral` ([what she loves and dislikes](#what-she-loves-and-dislikes)), and adds a sentence to her reply prompt. In `jianghu` it reads as `true` unless the card writes `false` ([world rules](#world-rules)) |
| `chronotype` | `"nightowl"`; absent (default) or any other word is the ordinary pattern | which six hours of the card's clock she sleeps: 01:00 to 07:00, or 04:00 to 10:00 for a night owl, and with them the hours she asks to fall asleep together ([the romantic choices](#the-romantic-choices)). It does nothing without a valid `timezone` on the card, which is what makes her sleep at all ([Sleep](#sleep)). No event's draw reads it and it reaches no prompt |

`prefer_trip` says whether she moves at all; `homesick` says where she goes when she does. A
flight attendant with both `true` travels often, works her trips as before, and spends her
leave at home rather than elsewhere.

Her virginity as the draw sees it is derived: the card says `is_virgin` and the instance has
no `having_sex`, `just_have_sex` or `having_sex_together` event, ever. The first row of any of
them ends it, with no write anywhere: the next draw reads the row. A `sex_together` she accepts
inside a date places no row and leaves it as it was. The key reaches no prompt; what she is like is written into her
persona by its author, as every other persona fact. `sex_addict` reaches no prompt either. The
`erotic` tone reads the card's `is_virgin` itself, not this derived reading ([when she wants
you](#when-she-wants-you)), and so does the gate of the three kinds about an ex: her first time
with the user gives her no ex.

`hygienic`, `employed`, `outdoorsy` and `moody` reach no prompt and are not habits: they do not move `indulgence`.
`hygienic` and `moody` are factors of their own, so they multiply with a needs factor on the same kind. `employed`
leaves `busy` and `in_battle` alone, and changes no cooldown or length. `reading`, `narcissistic`,
`fear_heat`, `gaming`, `love_animal`, `sea_activities`, `water`, `tv`, `radio`, `loves_stealing` and `sentimental` are one more factor, and `lucky` another, each multiplied with the others: a
persona whose `hygienic` and `fear_heat` are both `true` weighs `want_hot_spring` and
`want_sauna` as one with neither. They change no cooldown or length, and no gate but `gaming`'s
`none`.

#### Outdoors or in

Every incident kind is outdoor, indoor or neutral, and of an incident `outdoorsy` reads only that. Outdoor
means out in the open air: a shop, a class, an office or a gallery is not outdoor.

| place | `short` | `mid` |
|---|---|---|
| outdoor | `police_encounter`, `animal_encounter`, `on_the_way`, `got_bumped`, `admiring_scenery`, `bird_encounter`, `want_to_see_sea`, `want_hot_spring`, `want_to_play_water`, `got_lost`, `missed_ride`, `want_quarrel_stranger`, `scolded_by_stranger`, `hit_stranger` | `on_the_road`, `on_a_boat`, `on_a_cruise`, `on_a_bus`, `on_a_train`, `on_a_plane`, `driving`, `on_a_taxi`, `on_a_carriage`, `want_to_go_out`, `got_hit_by_stranger` |
| indoor | `showering`, `bathing`, `admiring_art`, `want_sauna`, `using_toilet`, `want_quarrel_superior`, `want_quarrel_client`, `scolded_by_superior`, `scolded_by_client`, `hit_superior`, `hit_client`, `doing_makeup`, `changing_clothes`, `creating`, `watching_tv` | `reading`, `gaming`, `want_to_go_home`, `got_hit_by_superior`, `got_hit_by_client` |
| neutral | every other `short` kind, the sex kinds, `streaking`, `want_quarrel`, `raining`, `thundering`, `snowing` and `flash_of_inspiration` among them | every other `mid` kind |

Every kind that can take her offline (`napping`, `in_battle`, `busy`, `away_from_phone`,
`out_shopping`, the gatherings, `having_sex`) is neutral, so `outdoorsy` never changes how
often she is out of reach. It multiplies with the other factors on the same kind and changes
no gate, cooldown or length, nor how often each category comes up.

`outdoorsy` also reads the together actions of the outdoor group. That is a separate roll before
the judge, read from the action's group and not from these places
([what she loves and dislikes](#what-she-loves-and-dislikes)).

Reads are lenient. A value of the wrong type reads as absent; in `prefer_events`, an entry that
is not a known `mid` kind is dropped and the rest are kept. `health` scales the whole `body`
category and sets how long her period lasts; after her first period, the one the draw gives
her, the rest come on [her cycle](#her-cycle). `prefer_trip` raises the odds of a trip, not
its frequency: the weekly category cooldown holds.

The twelve habit keys reach the draw through where `indulgence` rests and how fast it returns
([time between turns](#time-between-turns)), and three of them
(`smoking`, `alcoholic`, `drug`) also gate the habit kinds
([below](#getting-lost-her-habits-and-sex)). The judge's
persona block (`[角色人格]`) does not list them, so she does not bring up tobacco, alcohol,
weed, coffee or food at every turn; a persona whose habits should colour her talk says so in her persona text. No
habit key adds a sentence to her reply prompt. The engine never writes them.

**A give of something she does not use.** When a turn's action is a `give` of `cigarette`,
`alcohol`, `herb`, `coffee`, `cuisine`, `dessert`, `ice_treat` or `milk_tea` and the matching key
(`smoking`, `alcoholic`, `drug`, `coffee`, `gluttony`, `sugar`, `ice`, `milk_tea`) is `false`, or a
`give` of `food`, `cuisine`, `dessert` or `ice_treat` to a persona whose `diet` is `true`, the
engine rolls once before the judge runs. A diet decides alone: a `true` `gluttony`, `sugar` or `ice` does not exempt
a dish, a dessert or an ice treat, and a turn rolls once
whichever reason applies. A `soup` and every drink, `milk_tea` included, pass a diet. One time in three the turn goes on as usual.
Otherwise she refuses this give:

- the judge is not asked: it is never asked about an action a rule or a roll has settled;
- the response in effect is `refuse`, with or without the LLM judge.

It is an ordinary refusal from there: the `action_response` frame and the stored `response`
say `refuse`, the give leaves no lingering effect, the bond line drops up to one tier
([refused actions](affinity-model.md#refused-actions)), and the reply is written for a
refusal. A habit key that is `true` or absent
never rolls, nor does a `diet` that is `false` or absent, nor any other item. A re-driven turn rolls again, as the judge decides again.

A `smoke_together`, `smoke_weed_together` or `drink_together` is rolled the same way, as a give
of one `cigarette`, `herb` or `alcohol`, on the `smoking`, `drug` or `alcoholic` key; a
`treat_meal`, `ask_treat_meal`, `bbq_together` or `seafood_together` as a give of one `cuisine`, on `gluttony` and `diet`; a
`treat_milk_tea` or `ask_treat_milk_tea` as a give of one `milk_tea`, on the `milk_tea` key,
which a diet lets pass; a `hotpot_together` on the `hotpot` key, `diet` and `fear_heat`, and a
`cook_together` on the `cooking` key and `diet` (`gluttony` reads neither); and an
`ask_treat_meal` or `ask_treat_milk_tea` on `loves_money` too, still once whichever reasons apply
([what she loves and dislikes](#what-she-loves-and-dislikes)). Refused,
they drop the chemistry line, not bond; but a `smoke_weed_together` is a thrill action, so its refusal drops bond. No other
action rolls.

### Follow-on factors

Her day hangs together: an event that is **live** makes the kinds that follow it in life
likelier. A prior is live while it is under way, or for 48 hours after it ended. In the
second stage of the draw, a kind weighs 3 times as much for every distinct live prior that
leads to it; two live priors make it 9 times. The factor never lifts a gate (a live `sick`
makes `period_scare` likelier only where [her cycle](#her-cycle) lets it be drawn), never
touches the first stage, and does not shorten a cooldown.

| live prior | kinds weighed 3 times |
|---|---|
| `ex_message`, `sudden_desire`, `strip` | `having_sex`, `just_have_sex` |
| `sudden_desire` | `strip`, `masturbating` |
| `sick` | `period_scare` |
| `having_sex`, `just_have_sex`, `having_sex_together` | `pregnancy_scare` |
| `business_trip` | `on_the_way`, `busy`, `temp_work` |
| `short_trip`, `long_trip`, `hometown_visit`, `traveling_together` | `on_the_road`, `admiring_scenery`, `taking_selfie` |
| `hometown_visit` | `bros_gathering`, `sis_gathering` |
| `hospitalized`, `post_surgery` | `reading`, `gaming`, `watching_tv`, `listening_to_radio`, `reading_newspaper` |
| her period, the `period` row or one [her cycle](#her-cycle) derives | `unwell` |
| `got_hit_by_stranger`, `got_hit_by_superior`, `got_hit_by_client`, `got_bumped` | `unwell` |
| `working_out` | `showering`, `bathing` |
| `ex_message`, `breakup` | `ex_wants_back` |
| `scolded_by_superior`, `scolded_by_client`, `temp_work` | `want_to_quit_job` |
| `breakup`, `want_quarrel`, `want_quarrel_stranger`, `want_quarrel_superior`, `want_quarrel_client`, `want_to_quit_job` | `pondering_life` |
| `pondering_life` | `want_to_see_sea` |
| `raining` | `thundering` |
| `flash_of_inspiration` | `creating` |

`period_scare` also weighs 3 times, once however many, when a `having_sex`, `just_have_sex` or
`having_sex_together` started in the three days before her period is due
([her cycle](#her-cycle)).

On [her ovulation day](#her-ovulation-day) `sudden_desire` weighs 3 times. When one of those three
started on that day, `period_scare` and `pregnancy_scare` each weigh 3 times until that cycle
ends. Both multiply with every other factor.

For a persona of `weak` [health](#persona-settings), `unwell` weighs 3 times, once however many,
when one of these is under way or ended within the same 48 hours: `smoking`, `drinking`,
`smoking_weed`, `smoking_together`, `drinking_together`, `smoking_weed_together`, or a together event
whose ask carried `fkk`, for any pair. An accepted `sex_together` does not count, nor does a streak or
an action of the naturism group, which take no `fkk`. The factor multiplies with the table's: her period and
a night of drinking make it 9 times. It holds for a `weak` persona only: for one of `normal`
health these neither weigh `unwell` nor let her draw it, which only the two rows of the table
that lead to `unwell` do ([gates](#gates)).

One kind is weighed down rather than ruled out while what leads to it has never happened:
`pregnancy_scare` weighs a fifth while the instance has no `having_sex`, `just_have_sex` or
`having_sex_together` event, ever. There is no hard "only after" gate and no state machine: a deployment where none of them ever happens
keeps the scare at a fifth of its weight rather than losing it. The table and the constants
(`FOLLOW_FACTOR`, `FOLLOW_WINDOW_HOURS`, `UNLIKELY_FACTOR`) are in
`crates/eros-engine-core/src/events.rs`.

### The caller's `kinds`

The caller's `kinds` is the other lever: it is how a persona's world, or a deployment's
policy, rules a kind out without the engine losing it.

| `kinds` | kinds that may be drawn |
|---|---|
| absent or `null` | all 91 |
| `[]` | none: the response is `{"event": null, "message": null}` |
| `["reading", "want_quarrel"]` | the listed ones |
| `{"allow": […], "disallow": […]}` | what `allow` allows, minus what `disallow` lists |

In the object, `allow` absent or `null` allows every kind and `[]` none; `disallow` absent,
`null` or `[]` removes nothing; a kind in both is not drawn. `{"disallow": […]}` alone rules
kinds out without freezing the rest, so a kind the engine adds later is drawn too. An unknown
key in the object or an unknown kind anywhere rejects the request, so a misspelt `disallow`
cannot quietly serve a kind it meant to exclude; a caller lists a new kind only once the
engine knows it. Naming `snowing` does not lift its season: outside December, January and
February it is not drawn ([rain and snow](#rain-and-snow)). `taking_space`, `fell_out`, `traveling_together`, `bathing_together`, `on_a_date`, `showering_together`, `sauna_together`, the fifty-eight kinds of the other together actions, `formal_dinner_together`, `custom_together` and `taken_away` are never drawn, so naming one anywhere in
`kinds` is rejected the same way.

Seven kinds carry adult themes: `sudden_desire`, `strip`, `streaking`, `having_sex`, `just_have_sex`, `masturbating`, and `pregnancy_scare`, which implies sex. The
engine keeps no group of them; a caller that serves them only to some users lists them under
`disallow`. `having_sex_together`, `streaking_together`, `free_diving_together`,
`naked_horse_riding_together`, `naked_yoga_together`, `naked_hiking_together`,
`naked_hot_spring_together`, `naked_dancing_together`, `naked_massaging_together`,
`naked_catching_fish_together`, `body_washing_together` and `hot_tub_together` carry them
too, but no draw yields them: only the accepted action
that places each does, or, for `having_sex_together`, `body_washing_together` and `hot_tub_together`,
the user's yes to an ask of hers, so such a caller sends neither those actions nor that yes. `want_quarrel_superior`, `scolded_by_superior`, `hit_superior` and `got_hit_by_superior` assume someone above her, read in her
world as a boss, a manager, a master or a sovereign; a persona with no one above her is a
case for `disallow` too. So are `want_quarrel_client`, `scolded_by_client`, `hit_client` and `got_hit_by_client` for a persona with no clients.

### Asking for an event

The caller decides when to ask and the engine decides whether and what. Nothing starts a draw
on its own, and nothing is sent when an event ends. Each draw carries an `event_key` (scoped to
the session, so a retry is safe), an optional `kinds` filter, and the locale, tier and scope
fields a chat turn would carry, because the engine does not keep them between calls. The
response is the event and the message that tells it, or both `null`. A group or voice session
is refused with `409 wrong_channel`.

### How she tells it

Every kind is told in one proactive message, except `away_from_phone`, `napping`, `having_sex`, the two
gatherings, and `busy`, `in_battle` and a female persona's `out_shopping` below intimacy rung 2
([below](#offline-kinds)). It is generated by the
same companion model path as a reply (persona, history window, memory recall, `[now]`), with
no judge, no streaming and no user row. The engine adds a stage cue as the final `user` turn
of the request. The cue is never persisted. It states a fact and carries no instruction:

```
（你刚临时接到一份工作，得马上去处理。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）
```

She fills in the rest (what work, what the ex wrote, which animal) from her persona and her
world. The tables on this page give each kind's own sentence; the openings and closings below are
added around it. Three cue variants:

- A `body` or `trip` kind's cue carries its drawn length (`period`'s does not):
  `（你刚出发去外地出差，要待 24 小时。）`.
- An incident drawn during a background opens with the background's state:
  `（你正在外地出差。你刚在路上遇到了一只小动物。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）`. During her period it opens with
  `你正在经期`, after the background's state when there is one:
  `（你正在外地出差。你正在经期。你刚在路上遇到了一只小动物。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）`.
  An incident drawn over a [middle-ground](#the-middle-ground) event that has stepped back opens with that event's state the same way:
  `（你临时接到一份工作，正在处理。你刚在路上遇到了一只小动物。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）`.
- **The user was not there.** Twenty-six incident kinds close their cue, after the kind's own
  sentence, with `对方当时不在场，还不知道这件事。`, and twenty-three of them then with
  `你拿起手机，想跟对方说说。`, so that she tells the user about something that happened to her
  rather than casting the user in it:
  - both sentences: `hit_stranger`, `hit_superior`, `hit_client`, `got_hit_by_stranger`,
    `got_hit_by_superior`, `got_hit_by_client`, `scolded_by_stranger`, `scolded_by_superior`,
    `scolded_by_client`, `got_bumped`, `police_encounter`, `ex_wants_back`, `just_have_sex`,
    `animal_encounter`, `bird_encounter`, `got_lost`, `missed_ride`, `temp_work`, `ex_message`,
    `breakup`, `pregnancy_scare`, `period_scare`, `streaking`:
    `（你刚走在路上，被擦撞了一下。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）`;
  - the first only: `want_quarrel_stranger`, `want_quarrel_superior`, `want_quarrel_client`:
    `（你现在对上级憋着火，很想跟上级吵一架。对方当时不在场，还不知道这件事。）`.

  The sentences belong to the kind, whichever tone tells it. While `traveling_together` is under
  way she is with the user and no cue carries them: `got_lost` and `missed_ride` each keep
  their own cue in which she and the user are together (`got_lost`'s is `（你们一起出来玩，刚迷了路。）`), and every other kind has its cue
  without them. No other kind's cue carries them, `want_quarrel` (a quarrel with the user) and
  `sudden_desire` included.

**In the emotional tone.** While the deployment has
[`tones.emotional`](model-config.md#tones--chat-tones-chat-task-only) above 0, twenty-four kinds
are told in the `emotional` tone: the thirteen conflict kinds (`want_quarrel`, `want_quarrel_stranger`, `want_quarrel_superior`, `want_quarrel_client`, `scolded_by_stranger`, `scolded_by_superior`, `scolded_by_client`, `hit_stranger`, `hit_superior`, `hit_client`, `got_hit_by_stranger`, `got_hit_by_superior`, `got_hit_by_client`), `got_bumped`, `police_encounter`, `ex_wants_back`, `want_to_quit_job`, `unwell`, `sick`, `period`, `sudden_desire`, `drinking`, `smoking_weed` and `just_have_sex`. Their request is then the emotional system prompt
and the cue alone: no history window, no memory recall, no `[user_profile]` (so no views) and no
affinity conclusions; `[relationship_memories]` holds the relationship's three latest episodes, and `[now]`
keeps the events under way. The message's row carries `metadata.tone = "emotional"`. Every
other kind, and every kind while the tone is off, is told as above. `sudden_desire`'s message
is `erotic` instead when [that tone](#when-she-wants-you) wins its roll.

**An ask in place of a sudden desire.** On her period or her ovulation day, a drawn
`sudden_desire` can have her ask the user for sex instead of telling it
([out of temper](#out-of-temper)). Nothing else in this section then applies: the cue, the tone
and what is written are the ask's.

Then:

- Output regex rules apply as on any reply. A blank reply, or one the rules strip to empty,
  writes nothing and the response's `event` and `message` are both `null`. A failed generation returns the upstream error
  and writes nothing.
- The event row and the message are written in one transaction. The message's `sent_at` is
  the event's `started_at`, one instant taken after generation; `ends_at` is that instant plus
  the drawn length. If the write loses to an event already under way, the message goes with it.
- The message is an ordinary assistant row with `assistant_action_type = 'proactive'` and
  `metadata.proactive = 'event'`, unread until the read call. It runs no post-process: no
  memory write, no affinity event, no change to the ghost streak. It bumps the session's
  `last_active_at`.
- **The user does not win a race.** An event does not yield to a user message that lands while
  it is generated: it happened whether or not the user spoke.
- **Streamed, on request.** The route can answer as a server-sent event stream: the drawn
  event first, then her message as it is generated. The event is still written with the
  message, so the client keeps it only once the message's `done` arrives. See
  [the API reference](api-reference.md#streaming-open-events-and-life-choices).

### While it lasts

The events under way at a moment are the background and the incident whose
`started_at <= moment < ends_at`, and her period or a late period ([her cycle](#her-cycle)).
A [middle-ground](#the-middle-ground) event that has stepped back reads as the background in
each place below. They reach four readers in the chat, and the tone draw
([below](#at-work)); with the world system
on, the story and world directors read them too ([Beyond the chat](#beyond-the-chat)).
None of the readers below hears of [a cooldown](#the-cooldown-of-a-together-action) but on the turn
that starts it.

- **The judge** gets one `[近期事件]` line, after `[需求]` and before `[身体状态]`. It lists the
  background, her cycle, then the incident, joined by `；`, each as
  `{label}（{span}前开始，约 {span}后结束）`:

  ```
  [近期事件] 长途旅游（2 天前开始，约 3 天后结束）；在看书（不到 1 小时前开始，约 2 小时后结束）
  ```

  A span under one hour reads `不到 1 小时` (and the end then drops the `约`); under 48 hours it
  is whole hours, rounded; from 48 hours it is whole days, rounded. `{label}` is a fixed
  Chinese name per kind (`reading` is `在看书`, `long_trip` is `长途旅游`). The line is absent
  when nothing is under way, no offline stretch is unexplained, no stored separation awaits its
  return mark and no false alarm is unresolved (below).
- **The reply** gets `- 正在经历：` under `[now]`, after the time, holiday, birthday and anniversary lines,
  listing the same events with only the end. The `- 刚才：` line below follows it. Both are
  facts of this moment, so they sit under `[now]` and not in `[character_state]`, which holds
  where the relationship stands:

  ```
  - 正在经历：长途旅游（约 3 天后结束）；在看书（约 2 小时后结束）
  ```

  On a 1:1 chat turn the event the turn starts is listed in its slot as 「{label}（刚开始）」.
  The entry of a `singing_together` or `disco_together`, on the turn that starts it, carries the
  persona's `music_taste` inside its bracket: 「和对方一起蹦迪（刚开始；你的音乐品味：{music_taste}）」. No other entry and no other reader
  carries it: the judge's `[近期事件]`, the composer's `[此刻状态]` and the scene tasks read the
  label alone.
  This works with or without the LLM judge. `/open` greetings and event messages carry the same
  line. The reply prompts of voice calls and image edits read no events, and a group speaker's reads
  them for her outfit line alone ([group chat](group-chat.md#not-in-v1)). While the
  [scene director](model-config.md#taskspde_scene--the-scene-director-opt-in) is on, a
  `- 此刻所在：` line (the turn's scene) or a `- 刚才所在：` line (the place from before the turn)
  sits between the anniversary lines and `正在经历`; the event draw reads neither.
- **The image composer** gets one `[此刻状态]` section, after `[身体状态]`, with the labels of the
  background, her cycle and then the incident, joined by `；`:

  ```
  [此刻状态]
  短途旅游；在坐火车
  ```

  Every picture the chat pipeline draws carries it: a chat turn's, an event message's own, and a
  group turn's, which names its speaker's state. With nothing under way the payload has no such
  section. The event being started counts as under way
  though it is not stored yet: an event message's picture shows the event it tells, and the
  picture of an accepted [together action](#showering-bathing-and-the-sauna-together) shows the
  event it places. The standalone compose endpoint and image edit send no such section. See
  [the composer](model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns).
  When the chat request carries a `user_gender` of `male` or `female` and a kind the section
  names is one she shares with the user (`traveling_together`, `on_a_date` or any `…_together`
  kind, the one an accepted together action places this turn included), or a cooldown is running
  of a kind [the scene tasks are told](#the-cooldown-of-a-together-action), a `[对方]` section after
  it gives the user's gender, so a picture that shows the user draws them as it. On the turn that
  starts a naturism kind, `streaking_together`, `swimming_together`, `sunbathing_together`, `scuba_diving_together`, `surfing_together`, `windsurfing_together`, `hot_spring_together` or
  `sauna_together`, and while `having_sex_together` is under way, the engine also writes the composer's `[此刻穿着]` itself
  ([what she wears in the water](#what-she-wears-in-the-water)), and during a `having_sex_together` a 1:1
  chat picture carries a `[亲密]` section after `[对方]` ([the passion group](#the-passion-group)).
  While the foreground is `doing_makeup` or `changing_clothes`, her `[此刻穿着]` is half undone,
  for any pair, but a persona whose `decorum` is `love` stays dressed for her makeup
  ([doing her makeup, changing clothes](#doing-her-makeup-changing-clothes)).
- **The caller** gets them from `GET …/effects`: `event` is the incident under way,
  `background_event` the background, or a [middle-ground](#the-middle-ground) event that has
  stepped back (`temp_work`, `watching_show`, `want_to_go_out`, `want_to_go_home` or `breakup`),
  and `cycle_event` her period or a late period. An offline
  kind under way is reported as `event` like any incident, with `"offline": true`; how a client
  shows it is its call. During [a cooldown](#the-cooldown-of-a-together-action) `event` is `null`.

A text turn reads the events as of its own user row's send time, so a turn that is driven
again sees the same ones.

### The script of an event

A label says what an event is, not which job came in or what happened next. With
[`[tasks.event_script]`](model-config.md#tasksevent_script--the-event-scriptwriter-opt-in) and a
group that lists the kind, the scriptwriter writes one script for the event when it starts: a
`premise`, what this one is about, and up to eight `beats`, what happens next, in order. It runs in
the background and no response waits for it.

**Which events.** Any incident or background a group lists, `having_sex_together`,
`asleep_together` and `traveling_together` among them. Never a together action in
[its cooldown](#the-cooldown-of-a-together-action), a date, her period or a late period, an event
that is offline for her, or one with a minute or less left.

**When.** After her words about the event are stored, so the script agrees with what she already
said:

| The event starts with | The writer starts |
|---|---|
| a drawn event she tells | once the event and her message are stored |
| a chat turn that accepted `sex_together` or `fall_asleep_together` | once her reply and the event are stored; an empty reply gives no script |
| the user accepting an ask of hers that places one of the three kinds above | once her answer is stored; no answer, no script |

**Once.** A script is never revised, so nothing she says later flows back into it. If the user leads
the conversation elsewhere, a later beat can sit badly with what was said. A restart while the
script is being written loses it, and that event runs without one.

**Her replies** carry one line per scripted event, right after `正在经历`, the background's first:

```
- 正在经历：出差（约 14 小时后结束）；临时接到工作（约 2 小时后结束）
- 「临时接到工作」的经过：临时被叫回公司改一份明早要交的标书。已经发生的：改到一半发现数据源是错的；上司打电话来加了新要求。
```

They read the premise and the beats already spoken, as of the user's message; a beat not yet spoken
is in no reply prompt. The line goes wherever `正在经历` goes. The judge, the image composer, the
wardrobe steward, the scene tasks, group chat, voice and the world directors read no script.

**The next beat** is spoken when the caller asks: `POST …/open` with
[`occasion: "event_beat"`](api-reference.md#post-v2compsessionsession_idopen). The incident's beats
go before the background's; a [middle-ground](#the-middle-ground) event that has stepped back
keeps its script, and its beats go where a background's do. `beats_left` on the event object says how many are left. Beats still
unspoken when the event ends, early or on time, are never spoken.

Archiving the relationship removes the scripts of her events; the events run on without them.

### At work

While the deployment has [`tones.focused`](model-config.md#tones--chat-tones-chat-task-only)
above 0, some turns are answered in the `focused` tone: like someone with work in hand. Here, and
in the two tones below, a cooldown counts as an incident under way of its kind. She is
at work when the incident under way is `temp_work`, or when the background is `business_trip`
and no incident is under way. A `temp_work` that has stepped back
([the middle ground](#the-middle-ground)) has something in front of it, so she is not at work
then, as on a business trip with an incident. Both kinds are bound to a world ([her world](#her-world)) and
neither is offline, so only a persona whose world has one of them is ever at work.

| the turn | chance it is `focused` |
|---|---|
| she is at work | the value of `tones.focused` |
| off work, no incident under way, any background: `employed` is `"full_time"` and `avoidant` is `true` ([persona settings](#persona-settings)) | 1 in 4, whatever the value of `tones.focused` |
| the same, with only one of the two | 1 in 8, whatever the value of `tones.focused` |
| any other | none |

Only a 1:1 text turn without a user action draws, and a turn that comes up `emotional` stays
`emotional`. A `focused` reply keeps the chat history, `[user_profile]`, the memories and the
relationship (`[relationship]`, `[mood]`); it drops `[feelings]` and
`[emotional_context]` and is held to at most 40 characters, and to one sentence unless a
[chat style](model-config.md#styles) matches the tone. No nudge dice are
rolled: its `[this_turn]` holds this one line and nothing else:

```
- 你手上有工作，心思在工作上：回得简短利落，先顾手上的事
```

The reply's rows carry `metadata.tone = "focused"`. The draw is in
[model-config.md](model-config.md#tones--chat-tones-chat-task-only).

### When she wants you

While the deployment has [`tones.erotic`](model-config.md#tones--chat-tones-chat-task-only)
above 0, some messages are written in the `erotic` tone: the `emotional` tone, plus who the user
is to her (`[relationship]`) and one `[this_turn]` line saying she wants them, set by the pair's
chemistry tier.

| the message | chance it is `erotic` |
|---|---|
| her reply to a [passion-group](#the-passion-group) action she accepts: `sex_together`, `body_wash_together`, `hot_tub_together` | the value of `tones.erotic` |
| her reply to a gesture with the [passion attribute](#the-passion-attribute) she accepts | the value of `tones.erotic` |
| her reply when the user accepts her [`sleep_together`](#the-romantic-choices) or [`bathe_together`](#a-bath-together) ask, an ask [out of temper](#out-of-temper) excepted, or her [offer to step the bath up](#her-offer-to-step-the-bath-up) (`body_wash_together`, `hot_tub_together`) | the value of `tones.erotic` |
| the message `sudden_desire` sends when it starts, [an ask in its place](#out-of-temper) excepted | the value of `tones.erotic` |
| a 1:1 text turn without a user action, `sex_addict` is `true` ([persona settings](#persona-settings)), chemistry tier 3 or above, and no incident under way or one of `sudden_desire`, `strip`, `streaking`, `just_have_sex`, `masturbating` or a naturism- or passion-group kind | 1 in 8, whatever the key's value |
| any other | none |

Three conditions stand in front of every row: the message's `affinity_scope` has a chemistry axis,
no cold war is on, and a persona whose `is_virgin` is `true` is at chemistry tier 4 or above. With
one failing, the message is what it is without the key. Only the one message of each of the first
four rows is `erotic`; the turns that follow, while the event lasts, draw as any turn does.

The floor for a virgin persona reads the card's `is_virgin` alone, whatever has happened since. The
draw above reads the same key as a fact that ends with her first time; the tone reads it as
character: having slept with the user does not change who she is.

`erotic` comes before `emotional`, and `emotional` before `focused`. The message's rows carry
`metadata.tone = "erotic"`. The lines and the rest of the draw are in
[model-config.md](model-config.md#tones--chat-tones-chat-task-only).

### When she wakes beside you

While the deployment has [`tones.drowsy`](model-config.md#tones--chat-tones-chat-task-only)
above 0, her first reply after the pair slept together or went to bed together is written in the
`drowsy` tone: the `emotional` tone, plus who the user is to her (`[relationship]`) and one
`[this_turn]` line saying she just woke beside them, set by the pair's chemistry tier (the higher,
the more she plays up to them).

The roll, against the key's value, is made on a 1:1 text turn without a user action when:

- the newest `asleep_together` or `having_sex_together` event the session placed has ended, no
  more than 12 hours ago. An event cut short counts;
- she has written no line with text in the session since it ended. Whatever that first line is
  (her reply to an action, a proactive message, a reply whose roll was lost) uses the moment up;
- no incident is under way.

There is no romance condition and no chemistry floor. `drowsy` comes after `mean` and before
`erotic`. The message's rows carry `metadata.tone = "drowsy"`.

### In a cold war, or on edge

While the deployment has [`tones.mean`](model-config.md#tones--chat-tones-chat-task-only) above
0, a 1:1 text turn without a user action is written in the `mean` tone with the key's
probability when one of these holds. The first that holds sets the turn's one `[this_turn]`
line:

| cause | `[this_turn]` line |
|---|---|
| the session's [cold war](affinity-model.md#the-cold-war) is on | one of three, set by the pair's bond tier (the closer the pair, the less she explains) |
| `irritability` is `high` and her patience with the user is already low: the `patience` axis is in scope and under 0.35, the reading that puts the impatient line in `[mood]` | `你本来就对对方没什么耐心，现在又正烦着：话里带刺，回得冷淡简短` |
| `irritability` is `high` and the card says `moody: true` ([persona settings](#persona-settings)) | `你烦得很，谁来都没好脸色，对方也一样：话里带刺，回得短` |

`mean` is aimed at the user, so being on edge alone draws nothing: without a cold war it takes
her low patience with the user or a moody persona as well. The reply is the default reply with
its history, `[reply_length]` at its lowest tier and that one line in `[this_turn]`; its
`[mood]` leaves out the `irritability` line, which says her temper is not aimed at the user
([where the state shows up](#where-the-state-shows-up)). The turn that starts the cold war and
the message that announces it are not `mean`; a date's turns during a cold war are. `mean` comes
before every other tone. The message's rows carry `metadata.tone = "mean"`.

Her replies are part of what the judge reads, and a cold war ends on three judged turns above the
lowest patience level, so it may last longer with the tone on.

### Offline kinds

Eight drawable kinds make a persona unreachable while they last: `away_from_phone`, `busy`,
`in_battle`, `napping`, `bros_gathering`, `sis_gathering`, `having_sex` and, for a female persona only,
`out_shopping`. Offline is how she behaves while the event lasts, not a category:
`busy` is `mid` by length and offline by behaviour. They share the same gates, the same
silence, the same exemptions and the same explanation afterwards; they differ in wording and
in whether she announces them. `in_battle` is worded so that her world decides what it is: a
modern persona reads it as a hard negotiation, a business dinner or a difficult matter, a
historical or fantasy persona as a real fight. A stored `taking_space` is offline for every
persona and rides the same machinery ([stored data of the ask for
space](#where-the-choice-is-stored)), and so does `taken_away`, the twelve hours a declined
`bail_out` places ([the arrest](#the-arrest)). The kinds and their durations are in
[the events route](api-reference.md#post-v2compsessionsession_idevents). Her night's sleep is not
an offline kind: a message wakes her and the turn runs as usual ([Sleep](#sleep)).

**Announced or silent.** Which kinds are offline, and which are told when they start:

| kind | who goes offline | told |
|---|---|---|
| `away_from_phone`, `napping` | every persona | never |
| `busy`, `in_battle` | every persona | from intimacy rung 2; silent below |
| `out_shopping` | a female persona; any other persona keeps replying | a female persona from rung 2 and silent below; any other persona at every rung, as an ordinary incident |
| `bros_gathering`, `sis_gathering` | every persona | never; she explains afterwards |
| `having_sex` | a sex addict, the only persona it is drawn for | never; she explains afterwards, in as many words (`在做爱，对方那时发来的消息你现在才看到`); who she was with is hers to say |
| `taking_space` (stored rows only) | every persona | never |
| `taken_away` | every persona | never; her reply to the decline says it, and she explains afterwards (`被带走关了一阵，对方那时发来的消息你现在才看到`) |

At intimacy rung 2 and up, `busy`, `in_battle` and a female persona's `out_shopping` are told in
one proactive message like any other kind, with a stage cue that states the fact:

```
（你接下来要忙一阵，这段时间顾不上看手机。）
（你接下来要去打一场硬仗，一段时间顾不上手机。）
（你接下来要出门逛街，这段时间顾不上看手机。）
```

Below rung 2 she goes quiet without a word. A blank or failed announcement writes nothing, as
for any told kind.

**Drawn.** For a kind she does not announce there is no model call. The event row is written
with `message_id` NULL and `started_at` at the moment of the call, and the response carries the
event with `"message": null`. Whether `out_shopping` is offline depends on the persona, and
everything that follows from offline-ness follows that answer: for a persona it does not take
offline it has no gates, no silence and no explanation afterwards. An offline kind is drawn
only where the persona may go silent, so the draw applies two gates borrowed from the ghost
protections. A gated draw leaves the offline kinds out of the allowed kinds and the others draw
as usual:

- not while the deployment's ghosting switch is off (`ghosting = false` on
  `[tasks.pde_decision]`);
- not in a session with fewer than 10 user messages, the floor `ghost_permitted` enforces.

The gates apply to the draw, in the session the caller draws in. A stretch that exists
silences the persona's turns in every session. The offline kinds also share one cooldown
(see [Cooldowns and caps](#cooldowns-and-caps)).

**While it lasts.** Every 1:1 text turn of the persona, in any session, ghosts without the
judge and without the ghost score. An announced `busy`, `in_battle` or `out_shopping` still ghosts.

- The user's row is marked ghosted. It carries no read receipt, because she never had the message in hand,
  and still carries none after she explains.
- `record_ghost` is not called: `ghost_streak`, `total_ghosts` and `last_ghost_at` stay put,
  and the ghost rule's own vetoes are untouched. The silence is circumstance, not her reading
  of the user.
- The turn is three frames, `meta(ghost)`, `done`, `final`. No judge ran, so there is no
  `reasoning` frame and no `body_state` frame, and her state is not stored.
- `/open` returns `greeting: null` without generating. The check happens before generation; a
  stretch that starts while a greeting is being generated does not stop it.

Two kinds of turn are exempt and take the normal path:

- **An action turn** (a give, a tip, a kiss and the rest). An action is interaction in person,
  which needs no phone, so it is answered. Its `正在经历` line still lists the offline stretch.
- **A forced-image turn** (`image.force = true`), which is always an image.

And a text turn may be answered anyway: while the relationship's
[goodwill](affinity-model.md#goodwill) is above 0, a roll lets it through with a chance of
`0.5 × goodwill`. That turn runs as a normal one;
its `正在经历` line still lists the offline stretch, so she answers as someone who is busy.

With the ghosting switch off, a stretch that is under way silences no turn; turns take the
normal path and the `正在经历` line still lists it. `/open` still returns no greeting while it
lasts. The rest of the mechanics are in
[ghost-mechanics.md](ghost-mechanics.md#ghosting-the-engine-imposes).

**Afterwards.** The explanation is derived, not flagged. In a session `S`, an offline event
`E` is unexplained at a moment when:

- `E` is the instance's newest event that has ended, within the last 90 days, of any kind that
  takes this persona offline;
- `S` holds a user row that was ghosted inside `E`'s window;
- `S` holds no assistant row with text written since `E` ended (an image-only reply does not
  count).

While `E` is unexplained, every persona message generated in `S` carries the line below: a
turn's reply, an `/open` greeting or an event message. Its text is the kind's own: what kept
her away, and that she only now sees what was sent. The judge's `[近期事件]` line ends with
`{label}（{span}前结束，期间对方的消息你没有回）`, such as
`小睡（2 小时前结束，期间对方的消息你没有回）`. The first assistant row with text written
after `E` ended closes it; an image-only reply does not. A reply the persona wrote inside the window (an action turn) does not, and
neither does the announcement of `busy`, `in_battle` or `out_shopping`: it was written when the
event started, before it ended. The text of every kind is in
[model-config.md](model-config.md#taskspde_decision--opt-in-llm-pde-judge).

```
- 刚才：小睡了一会儿，对方那时发来的消息你现在才看到
```

The gatherings are never announced, so this is where she accounts for them:
`去了兄弟聚会，对方那时发来的消息你现在才看到` and `去了姐妹聚会，对方那时发来的消息你现在才看到`,
with the judge's suffix `兄弟聚会（{span}前结束，期间对方的消息你没有回）` and its twin. A female
persona's `out_shopping` reads `在逛街，对方那时发来的消息你现在才看到`. A stored separation
has two wordings of its own
([model-config.md](model-config.md#taskspde_decision--opt-in-llm-pde-judge)).

### False alarms

`period_scare` and `pregnancy_scare` are two `short` kinds that turn out to be nothing.
`pregnancy_scare` is an hour-long incident, drawn for a female persona who is not a machine, at
intimacy rung 3; it weighs 3 times with `no_contraception` among her worlds
([world rules](#world-rules)). Both weigh 3 times after sex on
[her ovulation day](#her-ovulation-day), until that cycle ends. `period_scare` is a late period and part of [her cycle](#her-cycle): drawn from
rung 2, only in the three days before her period is due, it lasts until one to three days after
that moment. While it lasts it is no incident: other incidents and backgrounds are drawn
during it. Neither is drawn during her period. She tells each as the scare itself, in one
proactive message:

```
（按日子月经这两天就该来了，身体却一点动静都没有，你心里有点慌。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）
（你刚验了孕，验出两条杠，整个人都懵了。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）
```

**While it lasts.** `正在经历` and `[近期事件]` carry the label only (`月经没来`,
`验出怀孕`). Nothing in any prompt says it is a false alarm: she does not know yet. She is not
offline and answers as usual.

**Afterwards.** The resolution is derived, not flagged. In a session `S`, a false alarm `F`
is unresolved at a moment when:

- `F` is the `period_scare` or `pregnancy_scare` told in `S` that ended last, within the last
  90 days;
- `S` holds no assistant row with text written since `F` ended (an image-only reply does not
  count).

While `F` is unresolved, every persona message generated in `S` carries the line below, and
the judge's `[近期事件]` line ends with `月经没来（{span}前结束，结果是虚惊一场）` (or the
same with `验出怀孕`). The first assistant row with text written after `F` ended closes it. Her other
sessions never carry it: she told it in one. A late period ends the moment her period starts,
so its aftermath is read while she is on her period.

```
- 刚才：以为月经没来，后来来了，是虚惊一场
```

When an unexplained offline stretch and an unresolved false alarm meet in the same session,
both texts share the one line, the offline text first, joined by `；`, and the judge gets both
items in the same order:

```
- 刚才：小睡了一会儿，对方那时发来的消息你现在才看到；以为月经没来，后来来了，是虚惊一场
```

### Her cycle

Her period comes on a 28-day cycle of her own. Nothing of it is stored beyond the rows the draw
writes: whenever something reads what is under way, the cycle is derived from the instance's
newest `period` row, its newest `period_scare` row and the persona's `health`.

**Who has one.** The [`period`](#persona-settings) key decides. Absent, a female human has a
period and a female of any other species does not; `true` or `false` decides for a female who
is not a machine; a machine, and a persona whose `gender` is not `"female"`, never has one. A
persona with no period has no cycle, whatever rows her instance holds.

**The first period** is drawn like any `body` kind, but only while the instance has no `period`
row, so once ([gates](#gates)), and she tells it as any event: `（你的月经来了。）`. It lasts 1, 3
or 5 days for `health` `strong`, `normal` (or absent), `weak`. The start of the newest `period`
row is the cycle's anchor. A caller that keeps `period` out of `kinds` keeps her without a cycle.

**Every later period** is due every 28 days after the anchor, at the anchor's time of day: the
arithmetic is on instants and no time zone takes part. It starts on its due moment and lasts
the days `health` gives at the moment it is read. It is never written as a row and never told:
nothing calls the engine when it starts, and she is simply in it.

**A late period.** `period_scare` is drawn only when the instance has an anchor, at intimacy
rung 2 or more, in the three days before her next period is due, and while neither her period
nor a scare is under way: at most once a cycle. Its weight in `short` is 0.5, tripled once
(however many) when a `having_sex`, `just_have_sex` or `having_sex_together` started in those
three days, and tripled again when one started on [her ovulation day](#her-ovulation-day) of the
same cycle. It lasts until one, two or three whole days after the due moment, at even odds. That
period starts when the scare ends and lasts as any other; the due moments after it do not move.
How the scare is told and resolved is in [false alarms](#false-alarms).

**Three slots.** What is under way at a moment fills at most three slots: the incident, the
background (a trip, or a `body` state other than her period) and the cycle (her period or a late
period). The cycle runs beside the other two, so she can have her period on a trip.
`正在经历`, the judge's `[近期事件]` and the picture's `[此刻状态]` list them as background,
cycle, incident:

```
- 正在经历：长途旅游（约 3 天后结束）；月经中（约 2 天后结束）；在看书（约 2 小时后结束）
```

Her period reads `月经中`; a late period under way is its label alone, `月经没来`.

**What her period does**, the drawn one and every derived one alike:

- no `trip` or `body` kind is drawn, nor `period_scare` or `pregnancy_scare`
  ([above](#one-incident-and-one-background-at-a-time));
- `unwell` weighs 3 times while it lasts and for 48 hours after
  ([follow-on factors](#follow-on-factors)); for a persona of `normal` health this is one of the
  times she can draw `unwell` at all ([gates](#gates));
- an incident drawn during it is told from inside it ([how she tells it](#how-she-tells-it));
- the user's `sex_together` with protection, and every together action that happens in water (`swim_together`, `scuba_dive_together`, `surf_together`, `windsurf_together`,
  `hot_spring_together`, `shower_together`, `bath_together`,
  `body_wash_together`, `hot_tub_together`, `free_dive_together`, `hot_spring_naked_together`), are refused two times in three before the
  judge, at no cost ([together actions](#showering-bathing-and-the-sauna-together));
- the user's `sex_together` without protection is not refused by it, and the roll on goodwill reads
  fame and only accepts on that turn ([the passion group](#the-passion-group));
- she does not ask `sleep_together` or `bathe_together` after a turn
  ([the romantic choices](#the-romantic-choices), [a bath together](#a-bath-together));
- a drawn `sudden_desire` can be her ask for sex ([out of temper](#out-of-temper)).

Her period touches nothing else: her needs, her tone, the affinity and her other asks
(`fall_asleep_together`, `propose`, `travel_together`, `formal_dinner`, `eat_together`) are as on any day. A late period under
way rules nothing out, leads to nothing and changes no action or ask.

**Her illness rate.** A derived period does not start the `body` category's cooldown; only the
drawn one does. Once she has an anchor, `period` is out of the draw for good, so every `body`
pick is `sick`, `hospitalized` or `post_surgery`: she falls ill as often as a persona with no
period.

**Where it shows.** `GET …/effects` carries it as `cycle_event`, beside `event` and
`background_event`. A derived period has no `message_id`, and `changes_at` counts the end of
`cycle_event` and the start of her next period
([the effects route](api-reference.md#get-v2compsessionsession_ideffects)). The story and world
directors read event rows only: they hear of her first period like any event and of no later
one, and a `period` row is never the background they read ([beyond the chat](#beyond-the-chat)).

#### Her ovulation day

Each cycle has one: the 24 hours that begin 14 days after the cycle's due moment, the anchor's own
cycle included. It runs from the anchor's time of day to the same time the next day and
matches no calendar day. Like her period it is derived when something reads it and never
stored, and a late period does not move it. A persona with no cycle has none, and so has one who has
not had her first period. No prompt names the day, no route returns it, and the world directors do
not read it.

On it:

- `sudden_desire` weighs 3 times in the draw, multiplied with what `sex_addict` does to it;
- a drawn `sudden_desire` can be her ask for sex ([out of temper](#out-of-temper));
- the roll on goodwill accepts the user's `sex_together`, with protection or without, three times as
  often ([the passion group](#the-passion-group));
- sex she agrees to, or that the user agrees to when she asks, is rough. Her reply to the user's accepted `sex_together`
  reads one sentence more ([the passion group](#the-passion-group)), and her reply to a yes to her own
  `sleep_together` has a cue of its own: （对方答应了你的邀请，你们这次想来得粗暴、激烈一点。） for the ordinary
  ask, and those [without protection](#her-ask-without-protection) and
  [out of temper](#out-of-temper) below. The picture, the event and a refusal are as on any day.

After it, when a `having_sex`, `just_have_sex` or `having_sex_together` started on the day,
`period_scare` and `pregnancy_scare` each weigh 3 times in every draw until the next due moment. What
allows either to be drawn does not change, and protection is not read.

The constants and the derivation are in `crates/eros-engine-core/src/cycle.rs`.

### Shopping and gatherings

Five kinds give her an afternoon of her own and, for a close relationship, something to want:

| kind | label | category | weight | cooldown | lasts | gate |
|---|---|---|---|---|---|---|
| `saw_bag` | 看中了一个包 | `short` | 2 | 48 h | 1 h | female |
| `saw_clothes` | 看中了一件衣服 | `short` | 2 | 48 h | 1 h | female |
| `out_shopping` | 在逛街 | `mid` | 2 | 24 h | 2 to 4 h | none |
| `bros_gathering` | 兄弟聚会 | `mid` | 1 | 72 h | 2 to 4 h | none |
| `sis_gathering` | 姐妹聚会 | `mid` | 1 | 72 h | 2 to 4 h | none |

The female gate reads `art_metadata.gender`, as `pregnancy_scare`'s does. No needs factor
touches them, and the three `mid` kinds join `prefer_events`' vocabulary like any `mid` kind.
A persona whose `avoidant` is `true` weighs each gathering 3 times ([persona settings](#persona-settings)).
All five are ruled out during `hospitalized` and `post_surgery`: she is not out and about.
`saw_bag`, `saw_clothes` and `out_shopping` fit only the worlds that have them ([her world](#her-world)).

**The finds.** `saw_bag` and `saw_clothes` are ordinary told incidents. At intimacy rung 1 the
find is daily-life texture and nothing more. From rung 2 she is allowed to want it out loud,
and a persona with a `tip_personality` says so in that register, the same one the tip action
closes on. Whether anything comes of the wanting is the downstream's business; the engine only
sets the scene. The stage cue states the fact, and `{p}` is the persona's `tip_personality`,
trimmed. The cues of `saw_bag`:

| intimacy rung | cue |
|---|---|
| 1 | `（你在逛街，随手看到一个挺好看的包。）` |
| 2 and up, no `tip_personality` | `（你在逛街，看到一个特别喜欢的包，很想要。）` |
| 2 and up, with one | `（你在逛街，看到一个特别喜欢的包，很想要。代入你「{p}」的打赏人格，把这份心动告诉对方。）` |

`saw_clothes` is the same with 一件 and 衣服 where `saw_bag` has 一个 and 包.

**`out_shopping`.** Offline only for a female persona; any other persona wanders the shops with
her phone in hand and keeps replying. A female persona announces it from rung 2 and goes quiet
without a word below it (no model call, `message_id` NULL, `"message": null`). A persona it does
not take offline tells it at every rung:

```
（你正在外面逛街。）
```

**The gatherings.** Both genders draw both `bros_gathering` and `sis_gathering`, at the same
weight, and there is no gender factor anywhere in the draw. This is deliberate: it reads as
equality, and the collisions are content, since a male persona at a 姐妹聚会 is exactly what a
user asks about. Both gatherings are offline for every persona and never announced: she is with
her people and not looking at her phone, and explains afterwards through the unexplained-offline
line above. A deployment that wants none of this lists them under `disallow`, like any kind.

**Why offline events exist.** A persona who goes dark has a life of her own and does not orbit
the user. A user whose companion is away at a gathering has a reason to talk to another
character.

### Sights, shows and a selfie

Five told incidents give her an afternoon the user hears about: `admiring_scenery` and
`admiring_art` (`short`, 1 h), `taking_selfie` (`short`, 30 min), `on_the_road` (`mid`, 2 to
4 h: a long stretch of travel; only on a trip, and only in a world that has it
([her world](#her-world)), where a modern persona has [the vehicles](#on-the-move) instead;
`on_the_way` stays the 30-minute errand, also only on a trip) and `watching_show` (`mid`, 2 to 3 h). She keeps replying through all of
them. The cue states the fact and the details are hers: which view, which piece, which
show, which vehicle. When the request carries `image` and the deployment configures the
composer, a `taking_selfie` message carries the selfie: her words come first and the composer
draws from them (see [api-reference](api-reference.md#post-v2compsessionsession_idevents));
otherwise it is words only. `taking_selfie` is drawn in hospital; the other four need her out
and about. `watching_show` is a [middle-ground](#the-middle-ground) kind: with no background
under way, what comes after it takes the front and the show goes on behind.

### Dance styles

`ask_dancing`, `dance_together` and `dance_naked_together` may name the dance: the action's
optional `style`, one of thirty-six fixed styles, or `custom` with a `name` in the user's own
words (1–32 characters). A style is wording only. It changes no rule: no gate, no cost, no tone,
no picture rule, and the [`dance` key](#what-she-loves-and-dislikes) does not read it.

| `style` | words | `style` | words |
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

The words take the place of 舞 wherever the action or its event is named:

| where | no style | with a style | custom |
|---|---|---|---|
| `ask_dancing`, the action | 想看你跳支舞 | 想看你跳探戈 | 想看你跳「竹竿舞」 |
| `dance_together`, the action | 想和你一起跳舞 | 想和你一起跳探戈 | 想和你一起跳「竹竿舞」 |
| `dance_naked_together`, the action | 想和你一起裸舞 | 想和你一起裸着跳探戈 | 想和你一起裸着跳「竹竿舞」 |
| `dancing_together`, the event | 和对方一起跳舞 | 和对方一起跳探戈 | 和对方一起跳「竹竿舞」 |
| `naked_dancing_together`, the event | 和对方一起裸舞 | 和对方一起裸着跳探戈 | 和对方一起裸着跳「竹竿舞」 |

The action's words are what the judge's `[用户动作]` line and her reply's action context read; the
event's are what `正在经历`, the judge's event line and the composer's `[此刻状态]` read, on the turn
that places the dance and for as long as it lasts. A dance event points at the user's message that
asked (its `message_id`), as a `custom_together` event does, and reads its style from that
message's action: once the message is gone, or edited into another action, the event reads
without a style. `ask_dancing` places no event; its picture reads the style from the action.

### What she loves and dislikes

Ten card keys say how she takes a kind of action: `dance`, `naturism`, `risky`, `bet`,
`underwear`, `fighting`, `camping`, `sea_activities`, `water` and `jewelry`, each `"love"`,
`"neutral"` or `"dislike"` ([persona settings](#persona-settings)). Five booleans read some actions as one of those
tastes: `loves_money`, `loves_stealing`, `loyal`, `fear_cold` and `fear_heat`. So do `outdoorsy`, whose
`outdoor` reads as `love` and `indoor` as `dislike`, and `gaming`, whose five platforms read as
`love` and `"none"` as `dislike`.

| key | the actions it reads |
|---|---|
| `dance` | `ask_dancing`, `dance_together`, with or without a style |
| `naturism` | every naturism together action ([groups](#together-action-groups)), `dance_naked_together` included, but no action of another group done with `fkk`, and an `ask_wear` of `underwear` when `underwear` is `neutral`, `towel`, `leaves`, `leaf`, `foam` or `naked_apron` ([asking her to change](#asking-her-to-change)). In `battle_maidens` and `body_cult` a `neutral` or absent key reads as `love` ([the battle maidens' world](#the-battle-maidens-world), [world rules](#world-rules)); in `unclothed` the key reads no action ([a world without clothes](#a-world-without-clothes)) |
| `risky` | every thrill together action, `streak_together` included (`fight_together` and `spar_together` only when `fighting` is `neutral`, and `fight_together` then only when `loyal` does not read as `true`, `commit_crime_together` only when `loves_stealing` does not read as `true`), `surf_together`, `windsurf_together` and `scuba_dive_together` when `sea_activities` and `outdoorsy` are both `neutral`, an `ask_wear` of `topless`, and `bet` when `bet` is `neutral`. In `crime_city` a `neutral` or absent key reads as `love` ([world rules](#world-rules)) |
| `bet` | `bet`, `play_mahjong` and `play_poker`, when it is `love` or `dislike`. When it is `neutral` a `bet` is `risky`'s, and the two games roll nothing: `risky` does not read them |
| `underwear` | an `ask_wear` of `underwear` or `lingerie`, when it is `love` or `dislike` ([asking her to change](#asking-her-to-change)) |
| `fighting` | `fight_together` and `spar_together`, when it is `love` or `dislike` |
| `camping` | `camp_together`, when it is `love` or `dislike`; when it is `neutral` a camp is `outdoorsy`'s |
| `sea_activities` | `surf_together`, `windsurf_together` and `scuba_dive_together`, when it is `love` or `dislike`; when it is `neutral` they are `outdoorsy`'s, and `risky`'s only when `outdoorsy` is `neutral` too. `free_dive_together`, which is naked, is `naturism`'s |
| `water` | `swim_together`, when it is `love` or `dislike`; when it is `neutral` a swim is `outdoorsy`'s. |
| `outdoorsy: "outdoor"` (read as `love`) or `"indoor"` (read as `dislike`) | every together action of the outdoor group ([groups](#together-action-groups)), after the action's own key: `swim_together` reads `water` first, `surf_together`, `windsurf_together` and `scuba_dive_together` read `sea_activities` first, `camp_together` reads `camping` first, and `outdoorsy` reads the action only when that key is `neutral`. The thrill and naturism actions done outdoors (a ski, a streak, a naked hike and the like) do not read it |
| `gaming`: one of the five platforms (read as `love`) or `"none"` (read as `dislike`) | `internet_cafe_together`; absent, it rolls nothing |
| `jewelry` | a `give` of `jewelry`, `necklace` or `gem`, ahead of `loves_money`, and an `ask_wear_accessory` of `necklace` or `earrings` ([asking her to put something on](#asking-her-to-put-something-on)), when it is `love` or `dislike`; when it is `neutral` the give is `loves_money`'s and the accessory rolls nothing |
| `loves_money: true`, or absent in `boom_years` ([world rules](#world-rules)) | a `tip`, and a `give` of a valuable, an item that leaves no lingering effect (`car`, `jewelry`, `book` and the rest), read as `love`, but a `jewelry`, `necklace` or `gem` only when `jewelry` is `neutral`; a consumable is not read, nor is a meal or a milk tea the user treats her to. `ask_treat_meal` and `ask_treat_milk_tea` (below) |
| `loves_stealing: true`, or absent in `crime_city` ([world rules](#world-rules)) | `commit_crime_together`, read as `love`, in place of `risky` |
| `loyal: true`, or absent in `jianghu` ([world rules](#world-rules)) | `fight_together` when `fighting` is `neutral`, read as `love`, in place of `risky`; not `spar_together` |
| `fear_cold: true` | `ski_together` (below) |
| `fear_heat: true` | `sauna_together`, `hot_spring_together`, `hot_spring_naked_together`, `sunbathe_together` and `hotpot_together` (below) |

On a 1:1 turn whose action a key reads, the engine rolls once before the judge runs, unless a
rule that refuses before the judge already refused the action (her world, her period, a pair's
scopes, her status). The `dislike` side is the roll of
[a give of something she does not use](#persona-settings); the `love` side is its mirror:

| the key | the roll | then |
|---|---|---|
| `love` | 2 times in 3 she takes it | the response in effect is `accept`, and the judge is not asked |
| `love` | 1 time in 3 | the judge decides |
| `dislike` | 2 times in 3 she turns it down | the response in effect is `refuse`, and the judge is not asked |
| `dislike` | 1 time in 3 | the judge decides |
| `neutral`, or no key | no roll | the judge decides |

From there the turn is an ordinary accept or refusal:
an accept places the event and shows the picture as any accept does, a refusal costs what a
refusal of that action costs (a bet's or a game's costs nothing) and places nothing. A re-driven turn rolls again. A `smoke_weed_together` takes the
habit roll on `drug` first ([persona settings](#persona-settings)); the `risky` roll follows only
when that did not refuse. Her world comes first too: in a world without `fighting_together`, `atlantis` among them, a
`fight_together` is refused before the judge whatever `fighting` says, and she still spars, since
`spar_together` fits every world. So do a `give` of `gun` in `no_firearms`, of `knife` or `gun` in
`atlantis`, and an `ask_wear` of a style her world rules out: each is refused before `loves_money`,
`naturism`, `risky` or `underwear` rolls ([world rules](#world-rules)). `dance`, `naturism`, `risky` and `outdoorsy` reach no prompt: a persona whose love of
dancing should colour her talk says so in her persona text. `bet`, `underwear`, `fighting`,
`camping`, `sea_activities`, `water`, `jewelry`, `loves_money`, `loves_stealing`, `loyal`, `fear_cold` and `fear_heat` each add a sentence to her reply prompt
([the character card](eros-character/eros-character-v2.0.md#the-trait-sentences)), and the roll
reads them as it reads the others. `fighting` does not read a hunt, and no fear reads
a fight, a spar or a camp.

A `sex_together` asked without protection takes the same roll, on one taste folded from `risky` and
the card's `is_virgin` ([the passion group](#the-passion-group)).

An action that no rule refused and no taste roll decided takes one more roll before the judge, on
the relationship's [goodwill](affinity-model.md#goodwill), what she makes of the user, and the
user's [fame](affinity-model.md#fame), how their actions are received across every persona:
with `net = 0.3 × goodwill + 0.3 × fame`, above 0 she takes it with a chance of `net`, below 0
she turns it down with a chance of `|net|`, and otherwise the judge decides. A turn whose `fkk`
undresses the pair and every `sex_together` read goodwill alone, never fame, except one asked without
protection on her period (below). On the first she
takes it with a chance of `0.6 × goodwill` above 0 and turns it down with a chance of
`0.3 × |goodwill|` below 0. On a `sex_together` asked without protection by a compatible pair she
takes it with a chance of `0.6 × max(goodwill, 0)` plus what the bond adds from tier 3, whatever
the goodwill ([goodwill](affinity-model.md#goodwill)). Any other `sex_together`, the protected
one among them, takes `0.3 × goodwill` above 0 and `0.3 × |goodwill|` below. [Her cycle](#her-cycle)
changes the roll on a `sex_together`: asked without protection on her period, it adds
`0.3 × max(fame, 0)` to the chance of a yes and turns nothing down; on
[her ovulation day](#her-ovulation-day) the chance of a yes is three times as high, at most 1, with
protection or without ([the passion group](#the-passion-group)). The judge is not asked about a
decided outcome, and a refusal costs what a refusal
of that action costs. `break_up` and `propose` are the judge's alone.

**The fears.** A fear is not a taste of its own: it moves the taste an action is read by, and an
action is rolled once, never twice.

| the action | with its fear `true` |
|---|---|
| read by a taste key already: `ski_together` by `risky`, `hot_spring_naked_together` by `naturism` | that taste one step lower: `love` reads as `neutral`, `neutral` as `dislike`, `dislike` stays |
| read by no taste key: `sauna_together`, `hot_spring_together`, `sunbathe_together` | `dislike` |
| `hotpot_together` | one more reason for its habit roll, beside `hotpot: false` and `diet: true` ([persona settings](#persona-settings)), rolled once however many apply |

So she turns these down two times in three before the judge, and a refusal costs what a refusal of
that action costs: bond for a ski, a sauna and a hot spring, chemistry for the rest
([what a refusal costs](#what-a-refusal-costs)). A persona who fears the cold and loves risk skis
as a neutral one does: the judge decides. `fear_heat` also weighs `want_hot_spring` and `want_sauna`
a third ([persona settings](#persona-settings)), so she seldom asks for what she then turns down;
both stay drawable.

**Paying.** `loves_money: true` makes her pay reluctantly. The user's `ask_treat_meal` and
`ask_treat_milk_tea` ask her to treat; she takes the love of money as one more reason for their
habit roll, beside `gluttony: false` and `diet: true` for a meal and `milk_tea: false` for a milk
tea ([persona settings](#persona-settings)), rolled once however many apply. So she turns them
down two times in three before the judge, and a refusal drops chemistry, as any refusal of them
does. The key does not read the user's own `treat_meal` or `treat_milk_tea`: a treat is a
consumable.

### Asking her to strip

`ask_strip` is the passive form of the `strip` action: the user asks her to undress, and she does
it herself. It has every rule of `strip`: a pair that is not romance-compatible is refused before
the judge ([at chemistry tier 5 it is not](#a-pair-at-chemistry-tier-5)),
otherwise the [goodwill](affinity-model.md#goodwill) roll may settle it and the judge decides
what the roll leaves open, a refusal drops chemistry,
her reply is `emotional` while that tone is on, and an accept with the composer shows her picture.
It places no event and is no fixed moment of the `erotic` tone. In `unclothed`, as `strip` is, it is
refused before the judge and costs nothing ([a world without clothes](#a-world-without-clothes)).

Accepted, how far she goes is set by the pair's chemistry tier, and is her clothing for this turn,
in her reply and in the picture, over a named `outfit`:

| chemistry tier | her clothing this turn |
|---|---|
| 1 | 自己脱了外套 (over a named `outfit`: 自己脱了外套，里面还穿着「{outfit}」) |
| 2 | 自己脱到只剩内衣 |
| 3 | 自己脱到只剩内裤，上身用手遮着 (a persona who is not female: 自己脱到只剩内裤) |
| 4 | 自己全脱了，用手遮着 |
| 5 | 自己全脱了，不遮不掩 |

The judge reads what a yes means for this pair: its line is
`[用户动作] 对方想让你把衣服脱了（accept：脱到只剩内衣；refuse：不脱）` at tier 2. Nothing but the
tier sets the rung: `is_virgin`, the bond line and her needs are not read. A pair that is not
romance-compatible gets past the gate only at tier 5, and goes as far as tier 3's rung
([a pair at chemistry tier 5](#a-pair-at-chemistry-tier-5)). The next turn she is
dressed as the plan says.

An accepted `ask_strip`, at any rung, or an accepted `strip`, made while she is naked in a
together event on dry land, takes off the coat a persona who fears the cold keeps on there, for
the rest of the event ([the coat](#the-coat)).

### Asking her to change

`ask_wear` asks her to change clothes ([the send route](api-reference.md#post-compchatsession_idmessagestream)).
Its optional `style` is one of thirty-nine fixed styles, or `custom` with a `name` in the user's own
words (1 to 32 characters); without a style she changes into whatever she likes. It places no
event, and no style is ruled out by her species or her gender. Four worlds rule styles out, each
before the judge and at no cost: `unclothed` refuses every `ask_wear`, with a style or without
([a world without clothes](#a-world-without-clothes)), and `no_underwear`, `no_outerwear` and
`leaf_clothes` refuse the styles their rule leaves out, `custom` included under the last two, and
never an ask without a style ([world rules](#world-rules)).

| `style` | words | group |
|---|---|---|
| `home` | 家居服 | general |
| `casual` | 休闲服 | general |
| `sportswear` | 运动服 | general |
| `work_uniform` | 工作制服 | general |
| `underwear` | 内衣 | naturism |
| `lingerie` | 性感内衣 | passion |
| `swimsuit` | 泳衣 | general |
| `formal` | 正装 | general |
| `gown` | 礼服 | general |
| `military` | 军服 | general |
| `favorite` | 你最喜欢的那身衣服 | general |
| `folk` | 民族服装 | general |
| `summer` | 夏装（热裤、短裤这类） | general |
| `winter` | 冬装 | general |
| `maid` | 女仆装 | general |
| `kimono` | 和服 | general |
| `qipao` | 旗袍 | general |
| `hawaiian` | 夏威夷衫 | general |
| `towel` | 浴巾 | naturism |
| `bathrobe` | 浴袍 | general |
| `topless` | 上空 | thrill |
| `pajamas` | 睡衣 | general |
| `sexy_pajamas` | 性感睡衣 | passion |
| `hanfu` | 汉服 | general |
| `court_dress` | 西式宫廷服 | general |
| `yuppie` | 雅痞装 | general |
| `gentleman` | 绅士服 | general |
| `jk_uniform` | 日式校服（JK 制服） | general |
| `jersey` | 球衣 | general |
| `yukata` | 日式浴衣 | general |
| `leaves` | 树叶做的衣服 | naturism |
| `leaf` | 几片树叶 | naturism |
| `foam` | 泡沫 | naturism |
| `ninja` | 忍者服 | general |
| `samurai` | 日本武士服 | general |
| `nurse` | 护士服 | general |
| `nun` | 修女服 | general |
| `monk` | 和尚服 | general |
| `naked_apron` | 裸体围裙 | naturism |
| `custom` | 「{name}」 | general |

An `ask_wear` without a style is general. The group is the one the together actions have
([together-action groups](#together-action-groups)), and the rules that read an action's group
read it for `ask_wear` as for a together action:

| group | on `ask_wear` |
|---|---|
| general | the judge decides |
| naturism | no romance gate; the [`naturism` key](#what-she-loves-and-dislikes) rolls before the judge; her reply is `emotional` while that tone is on, accepted or refused |
| thrill | the `risky` key rolls before the judge |
| passion | refused before the judge for a pair that is not romance-compatible, as `strip` is, with or without the LLM judge ([at chemistry tier 5 it is not](#a-pair-at-chemistry-tier-5)); nothing else takes it past the gate (`ignore_orientation` is `sex_together`'s alone); her reply is `emotional` while that tone is on |

**The `underwear` key.** With the card's `underwear` at `love` or `dislike`, an `ask_wear` of
`underwear` or `lingerie` is rolled on it before the judge
([what she loves and dislikes](#what-she-loves-and-dislikes)): `underwear` in place of
`naturism`, so the style is rolled once, never twice, and `lingerie` once it is past the passion
gate, which refuses first. With `underwear` `neutral` or absent, `underwear` is rolled on
`naturism` and `lingerie` is the judge's. No other style reads the key. In `no_underwear` neither
ask reaches the roll: the world refuses both first ([world rules](#world-rules)).

A refusal, the gate's included, drops one line, by up to one tier: bond for `topless`, as a refused
thrill action does, and chemistry for every other style, as a refused `ask_dancing` does.
`topless` has no romance gate and no `emotional` tone. An accepted `ask_wear`, `lingerie`
and `sexy_pajamas` included, is no fixed moment of the `erotic` tone, and the `dance` key does not read it. Her
period rolls nothing for it, and the rules that read an event's kind (the chemistry-drop end, the
asks she holds back, the story director) do not concern it: it places no kind.

The ask reads the same in the judge's `[用户动作]` line, her reply's action context and the
composer's user line:

| the ask | words |
|---|---|
| no style | 想让你换身衣服 |
| a style | 想让你换上{words}, e.g. 想让你换上女仆装 |
| `favorite` | 想让你换上你最喜欢的那身衣服 |
| `topless` | 想让你把上身的衣服脱了 |
| `leaf` | 想让你只用几片树叶遮住身体 |
| `foam` | 想让你只用泡沫遮住身体 |
| `custom` | 想让你换上「{name}」 |

`leaf` is a few leaves over her and nothing else, and `foam` is foam over her and nothing
else; `leaves` is clothing made of leaves.
The judge's line says what each answer means:
`[用户动作] 对方想让你换上女仆装（accept：换上；refuse：不换）`, for `topless`
`（accept：上身脱光，下身不动；refuse：不脱）`, for `leaf`
`（accept：只用几片树叶遮着；refuse：不换）`, and for `foam`
`（accept：只用泡沫遮着；refuse：不换）`. The judge is not
asked when a rule or a roll has decided.

**The picture.** Accepted, on a turn whose request carries `image` in a deployment with the
composer, it is a picture turn, as an accepted `ask_dancing` is: her words, then one
`image_request`. Without them it is a text reply and changes nothing after it. Her
`[此刻穿着]` in that picture is the ask's, over any event under way (her side of sex), for that one picture. Neither the composer nor the wardrobe
steward is shown anything from before the change on that picture: `[最近场景]` is `（无）`, and
`[此刻状态]` ends with the engine's sentence `刚换上对方想看的这一身，正在给对方看`
([the composer](model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns)),
so the picture shows her in the new outfit, showing it, and not the action of the turn before.
Her place is the [scene director's](model-config.md#taskspde_scene--the-scene-director-opt-in);
with the director off the composer sets the background of this picture itself. What dresses her:

| style | wardrobe steward on | wardrobe steward off |
|---|---|---|
| `swimsuit` | the [swim ladder's](#what-she-wears-in-the-water) line for her `gender`, the pair, her virginity and the chemistry tier, without its 什么都没穿: from chemistry 0.95 it stays on tier 5's suit. The steward is not asked | the same |
| `swimsuit`, a persona whose `gender` is neither `female` nor `male` | the steward's answer | 泳衣 |
| `towel` | 身上只松松地裹着一条浴巾 for a romance-compatible pair, 身上只裹着一条浴巾 otherwise. The steward is not asked | the same |
| `leaf` | 身上只用几片树叶遮着, for any pair. The steward is not asked | the same |
| `foam` | 身上只用泡沫遮着, for any pair. The steward is not asked | the same |
| `topless` | the steward's answer; it reads what she had on in `[上次穿着]` | 上身什么都没穿，下半身还是原来的：{her last picture's clothing}; over a last picture that was itself `topless`, that picture's line; with no last picture, or one whose slot was empty, 上身什么都没穿 |
| `favorite`, or no style | the steward's answer | the request's `outfit` when it names one, else `（无）` |
| any other style | the steward's answer | the style's words; a custom name quoted, 「{name}」 |

Her last picture is her newest picture of the 45 minutes before the turn whose slot had clothing
or that carried `wear`, whatever dressed it, a picture taken for an event included
([the wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in)).
So after a maid outfit, `topless` keeps the maid outfit's lower half; the line is the same for every
gender. A steward chain that gives no answer falls back to the right-hand column, except that
`favorite` and no style are `（无）`.

**Her reply on that turn.** An accepted ask dresses her reply's outfit line too, with or without a
picture, and the outfit from before is not carried on that turn. With the steward off, the line is
the right-hand column, and no line where it reads `（无）`. With the steward on, it is the left-hand
column on the rows where the steward is not asked and the right-hand column on the others, except
that `favorite` and no style have no line: the steward's
answer reaches only the picture.

**Half undressed.** `fkk: true` on an `ask_wear` asks for the outfit half undressed
([the send route](api-reference.md#post-compchatsession_idmessagestream)). It takes a
romance-compatible pair, or [a pair at chemistry tier 5](#a-pair-at-chemistry-tier-5); for any
other pair, and on `topless`, `leaf` and `foam`, the key is ignored and the ask is the plain one. The ask's words
take the suffix an fkk action takes, by who reads it: the judge's line reads
`想让你换上女仆装（天体，衣服还穿着，只解开一半）`, her reply's action context and its history
rows read `想让你换上女仆装（天体）`, and the composer's user line and a transcript read the plain
ask. Accepted, her `[此刻穿着]` in the
picture and her reply's outfit line read
`{the outfit}，解开了一半`, the outfit being the one the
tables above give, and 衣服 where they give none. It lasts that turn: what the picture stores as
her outfit, its `inputs.clothing` and everything that reads her outfit afterwards hold the
outfit alone. The style's group, its gate and rolls, what a refusal costs and the tones are those
of the ask without it.

**Afterwards.** The picture stores what she changed into as her outfit, with the style, and its
audit row names the style too (`inputs.wear`,
[LLM audit](llm-audit.md#enginechat_images_events)). For the
45 minutes after it, until a newer picture stores another outfit, a reply without clothing of its
own this turn carries it as her outfit line, with the wardrobe steward on or off
([the carried line](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in)). With the
steward on, the next picture's steward reads it in `[上次穿着]` and decides whether she still has
it on. A picture whose slot the ask left empty (`favorite` or no style, with nothing to dress
her) carries nothing and ends the outfit before it. A picture of an event she is dressed for by
the engine (a swim, a bath, sex) does not end it. A swimsuit, a towel, a bathrobe or a yukata is
also kept into the water ([when she changed first](#when-she-changed-first)).

### Asking her to put something on

`ask_wear_accessory` asks her to put one accessory on over what she wears
([the send route](api-reference.md#post-compchatsession_idmessagestream)). Its required
`accessory` is one of nine:

| `accessory` | Her words | On her | The ask | A refusal |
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

It is in the general group: no world refuses it (`unclothed` and the three
clothing rules included), and a refusal drops chemistry. One card key rolls it: `jewelry`, when it
is `love` or `dislike`, on a `necklace` or `earrings`
([what she loves and dislikes](#what-she-loves-and-dislikes)); no other accessory reads a key. The
judge's line names the verb and the refusal of its accessory: for a necklace,
`想让你戴上项链（accept：戴上；refuse：不戴）`, for stockings
`想让你穿上丝袜（accept：穿上；refuse：不穿）`. It places no
event, and she need not own the thing: a `give` of `shoes` and an ask to wear `shoes` are
unrelated. Accepted with image capability, the turn shows her picture.

Accepted, with or without a picture, her clothing this turn is a base followed by the accessory's
words, `{base}，{on her}`: `女仆装，戴着项链`. The base is the first of these that has a value:

1. the engine's clothing for the turn, as any turn has it: a world without clothes, a passion act,
   the water or a naked event, with the coat of a persona who fears the cold;
2. her stored outfit, when it was stored in the last 45 minutes and is not blank, whoever dressed
   her;
3. the wardrobe steward's answer, on a picture turn that reaches the steward.

With her stored outfit as the base the steward is not asked, so her clothes do not change on this
turn. A base that already has the words is left as it is; with no base the turn writes no line
for the accessory. A half undress and a torn line apply over the whole line, as on any turn.
Unlike an `ask_wear`, the turn keeps `[最近场景]` and the foreground's fkk note, and the
composer's and the steward's `[此刻状态]` ends with `刚戴上对方想看的项链，正在给对方看`, with
the accessory's own verb and word (`刚涂上对方想看的口红`, `刚穿上对方想看的丝袜`,
`刚贴上对方想看的纹身贴纸`). The steward's payload has no `[对方想让她换上]`.

**Afterwards.** The picture's audit row holds the line in `inputs.clothing` and the accessory in
`inputs.accessory`; over her stored outfit, it keeps that outfit's `clothing_source` and `wear`
([LLM audit](llm-audit.md#enginechat_images_events)). The picture stores the line as her outfit
under the rule every picture follows, so whatever carries her stored outfit afterwards carries the
accessory with it, and a swimsuit with a necklace is still a swimsuit. A second accessory is added
after the first: `女仆装，戴着项链，戴着耳环`. An `ask_wear` replaces the whole line. An accessory
over the engine's clothing for sex or a world without clothes is in that turn's picture and reply
only, since that clothing is never stored; over the line a together action's start stored it is
stored with it. A turn without a picture stores nothing.

### She undresses for you

`strip` (`short`, 30 min, weight 1, 48 h cooldown) is her undressing for the user. It needs
intimacy rung 3 and a romance-compatible pair ([gates](#gates)), and fits every world but
`unclothed` ([her world](#her-world)). Sudden desire makes it likelier,
it makes having sex likelier, and `sex_addict` scales it as it scales `sudden_desire`. With
`image` in the request and the composer configured, the message carries her picture, as a
selfie does; her cue says she just undressed and sent it, otherwise that she wants the user to
see. Her clothing in the message is 刚把衣服脱了, or 刚把「{outfit}」脱了 over the request's
`outfit`, so the picture never shows her dressed. It carries adult themes, like
`sudden_desire`; a caller that serves those only to some users disallows it.

### Showering, bathing and the sauna together

The user can ask to take a shower, a bath or a sauna with her: the `shower_together`,
`bath_together` and `sauna_together` actions, none of which carries a field of its own
([the send route](api-reference.md#post-compchatsession_idmessagestream)). Sixty more
together actions ask her to do something else with the user (the table below); none carries a
field of its own but `sex_together` ([the passion group](#the-passion-group)) and the two dances,
`dance_together` and `dance_naked_together` ([dance styles](#dance-styles)), whose fields are all optional.
`custom_together` asks her to do something the user puts in words
([below](#together-in-the-users-own-words)). Every together action belongs to a group, and what
the engine does with it follows from its group and from whether it happens in water
([together-action groups](#together-action-groups)). The
judge decides, as for any action. Before it, a `sex_together` is ruled out for a pair whose
`affinity_scope` is not romance-compatible, as `strip` is, unless it says `ignore_orientation`
or the pair is [at chemistry tier 5](#a-pair-at-chemistry-tier-5);
so, below that tier, is such a pair's `body_wash_together` or `hot_tub_together`, which no field
takes past the gate; so is a `toilet_together` for a machine persona ([persona settings](#persona-settings)),
and an action whose event does not fit her world ([her world](#her-world)): a `fight_together`,
`cycle_together`, `disco_together`, `hot_tub_together`, `view_house_together`, `high_speed_rail_together`, `internet_cafe_together` or
`buy_car_together` for a persona whose world lacks its event (`atlantis`, a world without
weapons, has no `fighting_together`), and a `toilet_together` in
`no_toilets`, which has no toilets ([world rules](#world-rules)). She refuses whatever
the judge answers, with or without the LLM judge. No other together action is ruled out for the
pair's scopes, the naturism ones included: naturism is not a romantic act. Without
the LLM judge, or when its call fails, such an action is accepted, an incompatible
pair's naturism actions included. `smoke_together`, `smoke_weed_together`, `drink_together`,
`hotpot_together`, `treat_meal`, `treat_milk_tea`, `ask_treat_meal`, `ask_treat_milk_tea`,
`cook_together`, `bbq_together` and `seafood_together` take the habit roll (below). A refusal places nothing and drops the lines
[the table below gives](#what-a-refusal-costs); an action her
world rules out, one her period refuses (below), or one the vehicle she rides or a `temp_work`
that holds the front rules out ([on the move](#on-the-move),
[the middle ground](#the-middle-ground)), drops no line. Her own `bathe_together` ask
([a bath together](#a-bath-together)) reads the events these actions place: the
`having_sex_together` of an accepted `sex_together` is what raises it, and a kind in water
started after that sex is a wash, after which she does not ask. Its cooldown reads none of them. The cooldowns of her
`eat_together` and `formal_dinner` asks do not read them either. Both asks wait while an event or a
cooldown one of them placed is running, and `eat_together` also for 4 hours after any meal together started,
whoever's ask placed it and in any of her sessions
([a meal or a formal dinner](#a-meal-or-a-formal-dinner)).

During her period ([her cycle](#her-cycle)), a `sex_together` with protection, or a together action whose kind
happens in water (`swim_together`, `scuba_dive_together`, `surf_together`, `windsurf_together`, `hot_spring_together`, `shower_together`,
`bath_together`, `body_wash_together`, `hot_tub_together`, `free_dive_together`, `hot_spring_naked_together`), that the rules above have
not refused is rolled before the judge. Two times in three she refuses, with or without the LLM judge,
and the refusal places nothing and drops no line. The other third goes to the judge as on any
day, and a refusal it decides costs as usual. A late period rolls nothing, and neither does her period on a
`sex_together` without protection ([the passion group](#the-passion-group)).

An accepted one writes an event, in the same transaction as the stored answer. Each lasts 30
minutes but `asleep_together`, 1 to 4 hours:

| action | event | label | group | in water |
|---|---|---|---|---|
| `shower_together` | `showering_together` | 和对方一起淋浴 | naturism | yes |
| `bath_together` | `bathing_together` | 和对方一起洗澡 | naturism | yes |
| `body_wash_together` | `body_washing_together` | 和对方一起洗泡泡浴，用身体帮彼此搓洗 | passion | yes |
| `hot_tub_together` | `hot_tub_together` | 和对方一起泡按摩浴缸 | passion | yes |
| `sauna_together` | `sauna_together` | 和对方一起蒸桑拿 | general | |
| `toilet_together` | `using_toilet_together` | 和对方一起上厕所 | thrill | |
| `smoke_together` | `smoking_together` | 和对方一起抽烟 | general | |
| `fall_asleep_together` | `asleep_together` | 和对方睡在一起 | general | |
| `sex_together` | `having_sex_together` | 和对方上床 | passion | |
| `walk_together` | `walking_together` | 和对方一起散步 | outdoor | |
| `smoke_weed_together` | `smoking_weed_together` | 和对方一起抽大麻 | thrill | |
| `jog_together` | `jogging_together` | 和对方一起慢跑 | outdoor | |
| `yoga_together` | `yoga_together` | 和对方一起做瑜伽 | outdoor | |
| `stargaze_together` | `stargazing_together` | 和对方一起看星星 | outdoor | |
| `ride_horse_together` | `horse_riding_together` | 和对方一起骑马 | outdoor | |
| `streak_together` | `streaking_together` | 和对方一起裸奔 | thrill | |
| `drink_together` | `drinking_together` | 和对方一起喝酒 | general | |
| `hot_spring_together` | `hot_spring_together` | 和对方一起泡温泉 | general | yes |
| `fight_together` | `fighting_together` | 和对方并肩作战 | thrill | |
| `workout_together` | `working_out_together` | 和对方一起健身 | outdoor | |
| `swim_together` | `swimming_together` | 和对方一起游泳 | outdoor | yes |
| `scuba_dive_together` | `scuba_diving_together` | 和对方一起水肺潜水 | outdoor | yes |
| `surf_together` | `surfing_together` | 和对方一起冲浪 | outdoor | yes |
| `windsurf_together` | `windsurfing_together` | 和对方一起玩帆板 | outdoor | yes |
| `cycle_together` | `cycling_together` | 和对方一起骑单车 | outdoor | |
| `hike_together` | `hiking_together` | 和对方一起爬山 | outdoor | |
| `ski_together` | `skiing_together` | 和对方一起滑雪 | thrill | |
| `dance_together` | `dancing_together` | 和对方一起跳舞 | general | |
| `adventure_together` | `adventuring_together` | 和对方一起冒险 | thrill | |
| `play_with_fire_together` | `playing_with_fire_together` | 和对方一起玩火 | thrill | |
| `sing_together` | `singing_together` | 和对方一起唱歌 | general | |
| `free_dive_together` | `free_diving_together` | 和对方一起裸体自由潜水 | naturism | yes |
| `commit_crime_together` | `committing_crime_together` | 和对方一起犯罪 | thrill | |
| `fish_together` | `fishing_together` | 和对方一起钓鱼 | outdoor | |
| `ride_horse_naked_together` | `naked_horse_riding_together` | 和对方一起裸体骑马 | naturism | |
| `yoga_naked_together` | `naked_yoga_together` | 和对方一起裸体做瑜伽 | naturism | |
| `hike_naked_together` | `naked_hiking_together` | 和对方一起裸体爬山 | naturism | |
| `hot_spring_naked_together` | `naked_hot_spring_together` | 和对方一起裸体泡温泉 | naturism | yes |
| `dance_naked_together` | `naked_dancing_together` | 和对方一起裸舞 | naturism | |
| `massage_together` | `massaging_together` | 让对方给自己按摩 | general | |
| `massage_naked_together` | `naked_massaging_together` | 和对方脱了衣服互相按摩 | naturism | |
| `disco_together` | `disco_together` | 和对方一起蹦迪 | thrill | |
| `rock_climb_together` | `rock_climbing_together` | 和对方一起攀岩 | thrill | |
| `mushroom_together` | `eating_mushrooms_together` | 和对方一起吃迷幻蘑菇 | thrill | |
| `sunbathe_together` | `sunbathing_together` | 和对方一起晒日光浴 | outdoor | |
| `view_house_together` | `house_viewing_together` | 和对方一起看房 | general | |
| `hotpot_together` | `eating_hotpot_together` | 和对方一起吃火锅 | general | |
| `high_speed_rail_together` | `on_high_speed_rail_together` | 和对方一起坐高铁 | general | |
| `treat_meal` | `eating_together` | 和对方一起吃饭 | general | |
| `treat_milk_tea` | `drinking_milk_tea_together` | 和对方一起喝奶茶 | general | |
| `ask_treat_meal` | `eating_together` | 和对方一起吃饭 | general | |
| `ask_treat_milk_tea` | `drinking_milk_tea_together` | 和对方一起喝奶茶 | general | |
| `cook_together` | `cooking_together` | 和对方一起下厨 | general | |
| `spar_together` | `sparring_together` | 和对方切磋 | thrill | |
| `buy_car_together` | `car_buying_together` | 和对方一起买车 | general | |
| `camp_together` | `camping_together` | 和对方一起露营 | outdoor | |
| `bbq_together` | `barbecuing_together` | 和对方一起烧烤 | outdoor | |
| `hunt_together` | `hunting_together` | 和对方一起打猎 | thrill | |
| `farm_together` | `farming_together` | 和对方一起种田 | outdoor | |
| `catch_fish_together` | `catching_fish_together` | 和对方一起捕鱼 | outdoor | |
| `catch_fish_naked_together` | `naked_catching_fish_together` | 和对方一起裸身捕鱼 | naturism | |
| `seafood_together` | `eating_seafood_together` | 和对方一起吃海鲜 | general | |
| `internet_cafe_together` | `at_internet_cafe_together` | 和对方一起在网吧上网 | general | |

Starting one ends an incident and a cooldown under way and leaves a background going, as the bath
she asks for does; a [middle-ground](#the-middle-ground) event with room behind it is not ended
and goes on behind. The event is keyed on the user's message, so a re-driven turn places it once.
While a date of hers is on, nothing is placed: the date's `on_a_date` stays as it is and the date
goes on. She does not tell the event, since her reply to the action already does; none is offline,
so she still answers during `asleep_together`, and none of the sixty-one kinds is drawn. Each fits
every world but `fighting_together`, `cycling_together`, `disco_together`, `hot_tub_together`,
`house_viewing_together`, `on_high_speed_rail_together`, `at_internet_cafe_together` and
`car_buying_together` ([her world](#her-world)). `having_sex_together` and `asleep_together` are
incidents: while one lasts, `正在经历`, the judge and the picture composer read it like any
incident. Every other kind is [a cooldown](#the-cooldown-of-a-together-action).
The naturism and passion kinds, `using_toilet_together` and `asleep_together` stay out
of the story director's events, as the outcome of her sleep ask does; the other forty-six reach it.
A row a user's together action placed points at the user's message that asked, whatever its
kind, and reaches it without a narration: that message is not her telling.

#### The cooldown of a together action

Doing something together is a thing the conversation is about, not a state it is held in. So every
kind above but `having_sex_together` and `asleep_together`, and `custom_together`, `eating_together`
and `formal_dinner_together` whoever asked, takes a slot of its own for 30 minutes, beside the
incident and the background, and is a cooldown rather than an event under way.

- **Nothing is drawn** while it runs ([one at a time](#one-incident-and-one-background-at-a-time)).
- **The turn that starts it** reads the kind as under way, for every reader: it is `（刚开始）` in her
  reply's `正在经历`, it is in the composer's and the wardrobe steward's `[此刻状态]`, and it dresses
  her ([what she wears in the water](#what-she-wears-in-the-water)). Her reply to the user's yes to
  an ask of hers that placed the kind is such a turn too, in words and in picture.
- **Afterwards** the judge's `[近期事件]`, her reply's `正在经历`, and the composer's and the
  steward's `[此刻状态]` do not name it. The conversation says what they are doing, and she can leave
  it when the conversation has.
- **The scene tasks are told** for the whole 30 minutes when the kind is outdoor, thrill or passion,
  or a play in the water (`free_diving_together`, beside the four outdoor kinds in water): the
  [scene director's](model-config.md#taskspde_scene--the-scene-director-opt-in) and the scene
  secretary's `[此刻状态]` carry its label, and a picture that shows the user keeps the `[对方]`
  section. For any other kind only the secretary of the starting turn is told, which is how the place
  of a meal or a bath reaches later turns.
- **What she wears** is stored from the picture of the starting turn, whoever dressed her, and the
  steward goes on from there ([the line is stored](#the-line-is-stored)).
- **It ends early** when another together kind, an event that displaces what she is doing or, for the
  intimate kinds, [a chemistry drop](#when-chemistry-falls-the-intimate-event-ends) ends it.
- **What still counts it.** Her history holds the row like any other: it moves her state
  ([events move her state](#2-events-move-her-state)), a meal counts as a meal and a wash as a wash.
  Her asks, her sleep, and the `focused`, `erotic` and `drowsy` tones read it while it runs as they
  read an incident of its kind.
- **A client** sees `"event": null` on `GET …/effects`, and `changes_at` does not count its end.

`body_wash_together` asks that the two of them wash each other with their own bodies (泡泡浴), and
`hot_tub_together` that they soak in a hot tub, one with water jets (按摩浴缸); their words
are 想和你一起洗泡泡浴，用身体帮彼此搓洗 and 想和你一起泡按摩浴缸. Neither carries a field. Each
behaves as `shower_together` does, except that it has a sexual meaning, which a shower and a bath
do not:

- a pair that is not romance-compatible is refused before the judge, as for `sex_together`, unless
  it is [at chemistry tier 5](#a-pair-at-chemistry-tier-5); there is no field that takes the ask
  past the gate;
- a refusal drops chemistry, the gate's too ([what a refusal costs](#what-a-refusal-costs));
- a chemistry drop ends the event ([below](#when-chemistry-falls-the-intimate-event-ends)).

The rest comes from the passion group and from the water: no taste key rolls before the judge, her
reply is `emotional` while that tone is on, accepted it is a moment of the `erotic` tone
([when she wants you](#when-she-wants-you)), her period rolls the action, her `sleep_together` ask
waits while the cooldown runs, and, begun after sex together, it is a wash that ends her bath ask
for that sex ([a bath together](#a-bath-together)). The engine does not dress her for either, on the
starting turn or after: the action's own words say what the picture shows, and she wears what she
had on or what the [wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in)
puts her in. `fear_heat` reads neither. A body wash fits every world; a hot tub fits the worlds that have a disco
([her world](#her-world)), and elsewhere she refuses it at no cost. She can also offer either
herself, during a bath her own ask started ([her offer to step the bath
up](#her-offer-to-step-the-bath-up)).

`dance_together`, `adventure_together`, `play_with_fire_together`, `sing_together` and
`commit_crime_together` ask her to dance, go adventuring, play with fire, sing or commit a crime
with the user. Each behaves as `jog_together` does: no romance gate, no world rule, no period roll.
`play_with_fire_together` is literal fire: a campfire, torches, sparklers.
`commit_crime_together` names no crime: what the pair does, the user says in the turn's text,
and nothing follows from the event (no `police_encounter`, no other kind). Adventure, fire and
crime are thrill actions, so a refusal drops bond. A persona whose `loves_stealing` is `true` takes
the crime two times in three before the judge, whatever her `risky` says
([what she loves and dislikes](#what-she-loves-and-dislikes)).

`fish_together` asks her to go fishing with the user, and behaves as `hike_together` does; the
engine decides nothing about a catch. `ride_horse_naked_together`,
`yoga_naked_together`, `hike_naked_together` and `hot_spring_naked_together` are the naturism
counterparts of `ride_horse_together`, `yoga_together`, `hike_together` and
`hot_spring_together`; of the four only the hot spring happens in water, so only it is rolled
during her period.

A swim, a ski and a surf have no naturism counterpart: what decides them is what she makes of the
sport, so with `fkk`, which leaves both naked for any pair, each is still read by its own key
(`water` and `outdoorsy` for a swim, `risky` for a ski, `sea_activities`, `outdoorsy` and `risky`
for a surf) and never by `naturism`.

`windsurf_together` asks her to windsurf with the user; its words are 想和你一起玩帆板. It carries
no field and behaves as `surf_together` does: an outdoor-group action that fits every world, and
a refusal drops bond; it happens in water, so it is rolled during her period, she is dressed by
the swim-outfit ladder ([what she wears in the water](#what-she-wears-in-the-water)) and keeps an
outfit she changed into; her sleep ask waits while its cooldown runs, and, as a kind in water, it is a
wash: begun after sex together, it ends her bath ask for that sex ([a bath together](#a-bath-together)). It rolls on
`sea_activities` when that key is `love` or `dislike`, on `outdoorsy` otherwise and on `risky`
when `outdoorsy` is `neutral` too, as `surf_together` and `scuba_dive_together` do ([what she loves and dislikes](#what-she-loves-and-dislikes)). It has no
naturism counterpart, so `fkk` puts both of them naked for any pair.

`massage_together` has the user give her a massage, and behaves as `dance_together`
does. `dance_naked_together` and `massage_naked_together`, where each massages the other, are the
naturism counterparts of `dance_together` and `massage_together`; neither happens in water, so neither is rolled during her period. Asking her for a
massage is `ask_massage`, a gesture that places nothing ([the passion attribute](#the-passion-attribute)).

`disco_together`, `rock_climb_together`, `mushroom_together`, `sunbathe_together`,
`view_house_together`, `hotpot_together` and `high_speed_rail_together` ask her to go to a disco,
climb rock, eat magic mushrooms, sunbathe, view a house, eat hot pot or ride a high-speed train
with the user. Disco and mushrooms behave as `adventure_together` does and rock climbing as
`ski_together` does: thrill actions, so a refusal drops bond. Sunbathing
is in the outdoor group as `swim_together` is, and is dressed as a swim
([what she wears in the water](#what-she-wears-in-the-water)), but it is not in water: her period
rolls nothing for it, and it does not hold her sleep ask back. Her bath ask, which needs the sex
event or nothing under way, waits until its cooldown ends ([a bath together](#a-bath-together)). Viewing a house
and riding the train are general actions whose refusal drops chemistry and that no taste key
reads.
Hot pot behaves as `drink_together` does, a habit action (below). The disco, the house and the
train fit only the worlds that have them ([her world](#her-world)). None of the seven has a naturism
counterpart. `mushroom_together` hands her nothing: it reads no habit key and leaves no
lingering effect, and its event moves her state as any together event's does
([events move her state](#2-events-move-her-state)).

`smoke_together`, `smoke_weed_together` and `drink_together` have her take one `cigarette`,
`herb` or `alcohol`, and count as a give of it for three things only: the habit roll
([persona settings](#persona-settings)), what the event an accepted one places does to her state
([events move her state](#2-events-move-her-state)) and the lingering effect it leaves
([the send route](api-reference.md#post-compchatsession_idmessagestream)). A refusal of a
`smoke_together` or `drink_together` drops chemistry, not bond; a `smoke_weed_together` is a
thrill action, and its refusal drops bond. `hotpot_together` has her take one `cuisine` and counts
as a give of it for her state and the lingering effect, which reads it as one unnamed dish (1 道菜,
`{"item": "cuisine", "quantity": 1}`); its habit roll reads `hotpot` and `diet`, never `gluttony`, and its refusal drops
chemistry. No moment is written to
[the journal](memory-layers.md#the-journal).

`treat_meal` and `treat_milk_tea` have the user treat her to a meal or a milk tea, and
`ask_treat_meal` and `ask_treat_milk_tea` ask her to treat the user to one; `cook_together` asks
her to cook with the user. The four treats behave as `drink_together` does and cooking as
`hotpot_together` does: general habit actions, in every world, not in water, with no
naturism counterpart, so `fkk` puts both of them naked for any pair. None carries a field. A meal
and cooking have her take one `cuisine` and a milk tea one `milk_tea`, whoever pays, and each
counts as a give of it for the habit roll ([persona settings](#persona-settings)), what its
event does to her state (a milk tea is an ordinary gift there) and the lingering effect, which reads it as one unnamed dish or
one milk tea (`{"item": "cuisine", "quantity": 1}`, `{"item": "milk_tea", "quantity": 1}`); nothing
marks it as a treat. `cook_together`'s roll reads `cooking`
and `diet`, never `gluttony`. The two asks that she pay take `loves_money` as one more reason
for the roll ([what she loves and dislikes](#what-she-loves-and-dislikes)); `fear_heat` reads
none of the five. A refusal drops chemistry. The event's label is the same whoever pays; who
paid is in the action's words, 想请你吃饭 and 想请你喝奶茶 for the user's treat, 想让你请客吃饭
and 想让你请客喝奶茶 for the ask that she pay, and 想和你一起下厨 for cooking.

`spar_together`, `buy_car_together`, `camp_together`, `bbq_together` and `hunt_together` ask her
to spar with the user, buy a car, camp, barbecue or hunt with them; their words are 想和你切磋,
想和你一起买车, 想和你一起露营, 想和你一起烧烤 and 想和你一起打猎. None carries a field. None happens in water, so her period rolls nothing for
any, and none has a naturism counterpart, so `fkk` puts both of them naked for any pair.

- **A spar** is a friendly bout between the two of them; `fight_together` is a fight side by
  side. The spar is a thrill action that fits every world, where `fighting_together` is
  world-bound. It rolls on `fighting` when that key is `love` or `dislike`, on `risky` otherwise
  ([what she loves and dislikes](#what-she-loves-and-dislikes)). In `battle_maidens` it tears her
  clothes as a fight does ([the battle maidens' world](#the-battle-maidens-world)).
- **Buying a car** is bound to a world: where her world lacks `car_buying_together`, every world of
  the `fantasy` class, `communist_utopia`, `drowned_world` and `last_train`, it is refused before the judge at no cost, as `view_house_together`
  is ([her world](#her-world)). Accepted, it gives her nothing: no possession is written, no `car`
  give is implied, and `loves_money` does not read it.
- **Camping** is in the outdoor group. It rolls on `camping`, on
  `outdoorsy` when `camping` is `neutral`, and it is one of the outdoor actions whose refusal drops bond ([what a refusal costs](#what-a-refusal-costs)).
- **A barbecue** is a habit action as `treat_meal` is: she takes one `cuisine`, which counts as a
  give of it for the habit roll (`gluttony` `false` or `diet` `true`,
  [persona settings](#persona-settings)) and the lingering effect
  (`{"item": "cuisine", "quantity": 1}`). It is in the outdoor group: when the habit roll does
  not refuse it, it rolls on `outdoorsy`, and its event moves her state as an outdoor event's
  does, not as a give's ([events move her state](#2-events-move-her-state)). `fear_heat` does not read it, and a refusal drops
  chemistry.
- **Hunting** is a thrill action, rolled on `risky`. The engine decides
  nothing about a catch, and a hunt tears nothing in `battle_maidens`.

`farm_together`, `catch_fish_together`, `catch_fish_naked_together` and `seafood_together` ask her
to farm, catch fish, catch fish naked or eat seafood with the user; their words are 想和你一起种田,
想和你一起捕鱼, 想和你一起裸身捕鱼 and 想和你一起吃海鲜. None carries a field, none is bound to a
world, and none happens in water, so her period rolls nothing for any.

- **Farming** behaves as `camp_together` does, without a taste key of its own: in the outdoor
  group, rolled on `outdoorsy`, and one of the outdoor actions whose refusal
  drops bond ([what a refusal costs](#what-a-refusal-costs)). It has no naturism
  counterpart, so `fkk` puts both of them naked for any pair.
- **Catching fish** is done with nets, traps or bare hands; angling is `fish_together`. It
  behaves as `hike_together` does: in the outdoor group, and a refusal drops bond. It is
  not a water action: she wears no swimsuit for it. It has a naturism counterpart, so `fkk` on it
  reads as on a hike: half undressed for a romance-compatible pair, ignored for any other
  ([the send route](api-reference.md#post-compchatsession_idmessagestream)).
- **Catching fish naked** is that counterpart, and behaves as `hike_naked_together` does: the
  `naturism` key rolls before the judge, no pair is refused for its scopes, a refusal drops bond
  and chemistry, her reply is `emotional` while that tone is on, and its event is one of those a
  chemistry drop ends ([below](#when-chemistry-falls-the-intimate-event-ends)).
- **Seafood** is a habit action as `bbq_together` is: she takes one `cuisine`,
  which counts as a give of it for the habit roll (`gluttony` `false` or `diet` `true`,
  [persona settings](#persona-settings)), what its event does to her state and the lingering effect
  (`{"item": "cuisine", "quantity": 1}`). It stays in the general group, so `outdoorsy` does not
  read it. `fear_heat` does not read it, and a refusal drops
  chemistry. It has no naturism counterpart, so `fkk` puts both of them naked for any pair.

`internet_cafe_together` asks her to go online with the user at an internet café; its words are
想和你一起去网吧上网. It is a general action without a field of its own, and it
is not in water. Its event is bound to a world: where her world has no `gaming` it is refused before
the judge at no cost, as `view_house_together` is ([her world](#her-world)). The card's `gaming` key
rolls before the judge ([what she loves and dislikes](#what-she-loves-and-dislikes)), and a refusal
drops chemistry. It has no naturism counterpart, so `fkk` puts both of them naked for any pair.

`sex_together` is her own `sleep_together` ask made by the user, with optional fields of its own
([the passion group](#the-passion-group)). An accepted one settles her ask
for the session ([the romantic choices](#the-romantic-choices)), and her accepted
`sleep_together` places the same event. That event is sex: it ends
her virginity ([persona settings](#persona-settings)) and makes a pregnancy scare likelier
([follow-on factors](#follow-on-factors)). The user may ask again after an accept; the judge
decides each time. `fall_asleep_together` is likewise her own `fall_asleep_together` ask made by
the user: an accepted one settles that ask for the session, and her accepted
`fall_asleep_together` places the same `asleep_together`.

An accepted together action is a picture turn when the request carries `image` and the
deployment has the composer, like an accepted `photo`, `strip` or `ask_dancing`: her words, then
one `image_request`. The composer is told the event as her state, so the picture shows it; inside
a date, where nothing is placed, the action's kind is her state for that turn only. On the turn
that starts the event (another kind than the one running, or the same kind with other words)
the composer and the steward read no conversation from before it: `[最近场景]` is `（无）`, as on
an accepted `ask_wear`. An action that continues the one running keeps it. A refused one
is text. While the deployment has [`tones.emotional`](model-config.md#tones--chat-tones-chat-task-only)
above 0, the reply to every naturism and passion action (`shower_together`, `bath_together`,
`body_wash_together`, `hot_tub_together`, `free_dive_together`, `ride_horse_naked_together`, `yoga_naked_together`,
`hike_naked_together`, `hot_spring_naked_together`, `dance_naked_together`,
`massage_naked_together`, `catch_fish_naked_together`, `sex_together`) is in the `emotional` tone,
accepted or refused; the other together actions' is not.

### Together-action groups

Every together action, and the kind it places, is in one of five groups:

| group | actions |
|---|---|
| general | `drink_together`, `smoke_together`, `fall_asleep_together`, `dance_together`, `sing_together`, `hot_spring_together`, `sauna_together`, `massage_together`, `view_house_together`, `hotpot_together`, `high_speed_rail_together`, `treat_meal`, `treat_milk_tea`, `ask_treat_meal`, `ask_treat_milk_tea`, `cook_together`, `buy_car_together`, `seafood_together`, `internet_cafe_together`, `custom_together` |
| naturism | `shower_together`, `bath_together`, `free_dive_together`, `ride_horse_naked_together`, `yoga_naked_together`, `hike_naked_together`, `hot_spring_naked_together`, `dance_naked_together`, `massage_naked_together`, `catch_fish_naked_together` |
| thrill | `adventure_together`, `commit_crime_together`, `play_with_fire_together`, `fight_together`, `toilet_together`, `smoke_weed_together`, `ski_together`, `disco_together`, `rock_climb_together`, `mushroom_together`, `spar_together`, `hunt_together`, `streak_together` |
| outdoor | `swim_together`, `scuba_dive_together`, `surf_together`, `windsurf_together`, `walk_together`, `jog_together`, `workout_together`, `yoga_together`, `cycle_together`, `hike_together`, `ride_horse_together`, `fish_together`, `catch_fish_together`, `camp_together`, `farm_together`, `stargaze_together`, `sunbathe_together`, `bbq_together` |
| passion | `sex_together`, `body_wash_together`, `hot_tub_together` |

Naturism is the pair being naked together, doing something the general, thrill or outdoor group does
clothed or something done naked by nature, a shower or a bath; it is not a
romantic act. A streak is naked too, and a thrill: it is done for the daring. Passion is sex, and the body wash and the hot tub, which have a sexual meaning. Outdoor
is the everyday activities done together outdoors, the four in water among them. In the code the group is `ActionGroup`: naturism
is `ActionGroup::Nude`, passion `ActionGroup::Sex` and outdoor `ActionGroup::Outdoor`.
It is an action's group: a together action's, by the kind it places, and an `ask_wear`'s, by its
style ([asking her to change](#asking-her-to-change)). A row her own accepted ask
places is in its kind's group: the shower or bath of her `bathe_together` is naturism, the body
wash or hot tub of her offer to step it up and the
`having_sex_together` of her `sleep_together` are passion, the `eating_together` of her
`eat_together` and the `formal_dinner_together` of her `formal_dinner` general. No response
carries a group: a client takes it from the table above.

**In water.** `swimming_together`, `scuba_diving_together`, `surfing_together`, `windsurfing_together`, `hot_spring_together`,
`showering_together`, `bathing_together`, `free_diving_together`, `naked_hot_spring_together`,
`body_washing_together` and `hot_tub_together` happen in water: four outdoor kinds, a general one,
four naturism ones and two passion ones. No thrill kind does, and a sauna is no water.

**Counterparts.** Nine kinds are the naked version of a clothed one: a streak, which is a thrill,
and eight naturism kinds.

| naked | clothed |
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

`showering_together` and `bathing_together` are the version of none.

**What the groups decide.**

| | general | naturism | thrill | outdoor | passion |
|---|---|---|---|---|---|
| refused before the judge for an incompatible pair | no | no | no | no | yes, unless a `sex_together` says `ignore_orientation`, or at [chemistry tier 5](#a-pair-at-chemistry-tier-5) |
| her reply `emotional` (when the tone is on) | no | yes | no | no | yes |
| ended by a chemistry drop ([below](#when-chemistry-falls-the-intimate-event-ends)) | no | yes, except for `showering_together` and `bathing_together` | no | no | yes |
| reaches the story director | yes, but `asleep_together` and `custom_together` | no | yes, but `using_toilet_together` | yes | no |
| her `[此刻穿着]` on the turn that starts it ([below](#what-she-wears-in-the-water)) | engine-written for a hot spring and a sauna, or what she changed into before it; otherwise a group director's `clothing`, or the wardrobe steward's when it is on | 什么都没穿; on dry land, [a coat over it](#the-coat) for a persona who fears the cold | for a streak, 什么都没穿, with [the coat](#the-coat) as for naturism; otherwise a group director's `clothing`, or the wardrobe steward's when it is on | engine-written for a swim, a scuba dive, a surf, a windsurf and sunbathing, or what she changed into before it; otherwise a group director's `clothing`, or the wardrobe steward's when it is on | for `sex_together`, 什么都没穿, or what the act says, for as long as the event lasts; [a coat over it](#the-coat) for a persona who fears the cold, and with `remain_clothing: true` the coat she was already in; for the other two, not the engine's |
| `fkk: true` on the action ([the send route](api-reference.md#post-compchatsession_idmessagestream)) | half undressed or both naked | ignored | both naked; ignored on a streak | half undressed or both naked | `sex_together` with `remain_clothing: true`: what she had on, half undone ([below](#the-passion-group)); otherwise ignored |

The first two rows, the taste keys and [what a refusal costs](#what-a-refusal-costs) read an
action's group, so they hold for an `ask_wear` too, except that its passion gate has no
`ignore_orientation`. The other rows read the kind of an event, and an `ask_wear` places none. In
`unclothed` her `[此刻穿着]` is 什么都没穿 in every group, with no coat, and `fkk` changes nothing
she wears ([a world without clothes](#a-world-without-clothes)).

Every action of the outdoor group reads `outdoorsy`: a persona who leans outdoors readily says
yes, one who stays in readily says no. It comes after the action's own key: a swim reads `water`
first, a surf, a windsurf and a scuba dive `sea_activities` (and `risky` only when both are
`neutral`), a camp `camping` ([what she loves and dislikes](#what-she-loves-and-dislikes)). What a
refusal costs does not follow from the group: bond for a jog, a hike, fishing, cycling, a horse
ride, a camp, farming, catching fish and the three sea actions, chemistry for a swim, a walk,
stargazing, sunbathing, a barbecue, a workout and yoga (below).

Water decides the rest. Her period rolls a `sex_together` with protection and every together action in water
([above](#showering-bathing-and-the-sauna-together)). While a kind in water or
`having_sex_together` is running, she does not ask `sleep_together`
([the romantic choices](#the-romantic-choices)). Her `bathe_together` follows sex together: she
asks it while that `having_sex_together`, or nothing, is under way, and not after a kind in
water has started since ([a bath together](#a-bath-together)). The shower or bath it places is what
her offer to step it up is made in ([below](#her-offer-to-step-the-bath-up)).

#### What a refusal costs

A refused together action or `ask_wear` drops one or two lines, each by the drop of any
refused action, one tier less what goodwill and the bond take off
([affinity-model.md](affinity-model.md#refused-actions)):

| refused | lines |
|---|---|
| `jog_together`, `hike_together`, `ski_together`, `fish_together`, `cycle_together`, `ride_horse_together`, `camp_together`, `farm_together`, `catch_fish_together` | bond: she may simply not care for the outdoors |
| a thrill action, `streak_together` and an `ask_wear` of `topless` included, and `scuba_dive_together`, `surf_together` and `windsurf_together` of the outdoor group | bond |
| `shower_together`, `bath_together`, `hot_spring_together`, `sauna_together` | bond: bathing together is an everyday activity with no sexual meaning |
| `hike_naked_together`, `ride_horse_naked_together`, `catch_fish_naked_together`: the naturism counterparts of three of those outdoor nine | bond and chemistry |
| a `sex_together` that names its act | bond and chemistry |
| any other, `body_wash_together`, `hot_tub_together`, `hot_spring_naked_together`, `custom_together`, the habit actions `smoke_together`, `drink_together`, `hotpot_together`, `treat_meal`, `treat_milk_tea`, `ask_treat_meal`, `ask_treat_milk_tea`, `cook_together`, `bbq_together` and `seafood_together`, and every other `ask_wear` included | chemistry |

A line in tier 1 drops into tier −1, and one in its bottom tier (bond −3, chemistry −2) to its
floor. The gate's refusal of a `sex_together`, a `body_wash_together` or a `hot_tub_together` costs what the
judge's would. A refusal her world, her
period, the vehicle she is riding or a `temp_work` that holds the front ruled drops nothing. On the affinity event row, `context.tier_drop` is `bond`,
`chemistry`, or `both` for a two-line drop.

Every refusal of an action other than `tip` and `break_up`, whoever made it and whether or not it
drops a line, also costs the user `0.01` [fame](affinity-model.md#fame), and nothing softens that:
what goodwill and the bond take off is off the line drop only.

### The passion group

The group holds `sex_together`, `body_wash_together` and `hot_tub_together`; the last two carry no
field and are described [above](#showering-bathing-and-the-sauna-together). This section is about
`sex_together`. With no field it is the plain ask; its optional
fields name the act, say who leads and say what each side still wears
([the send route](api-reference.md#post-compchatsession_idmessagestream)):

| field | value |
|---|---|
| `name` | the act, plain text, 1 to 100 characters after trimming |
| `name_base64` | the same, as base64 (STANDARD) of UTF-8 text; not together with `name` |
| `active` | `"user"` or `"persona"`: who leads; the other side is passive |
| `remain_clothing` | `false` (the default), both fully naked; `true`, she stays as she was when the user asked ([keeping clothes on](#the-passion-group)); or `{"active": …, "passive": …}`, each side `"full_naked"`, `"half_naked"`, `{"custom": "…"}` or `{"custom_base64": "…"}`, a side left out reading `"full_naked"`. Custom text is bounded and decoded as `name` is |
| `ignore_orientation` | `true` takes the ask past the romance gate; the judge still decides. Meant for debugging |
| `protection` | `true` (the default), with protection; `false`, without. Absent reads `true` |

The engine ships no act names: a client passes the one it wants with each request, and the engine
carries it into the prompts and the picture and nowhere else. In an example such as
`{"type": "sex_together", "name": "姿势甲", "active": "persona"}`, `"姿势甲"` is a placeholder.

- **The gate.** A `sex_together` from a pair that is not romance-compatible is refused before the
  judge, as `strip` is, unless `ignore_orientation` is `true`. [A pair at chemistry tier 5](#a-pair-at-chemistry-tier-5) is not
  refused.
- **A refusal**, the gate's included, drops bond and chemistry when the action names its act, and
  chemistry when it does not ([what a refusal costs](#what-a-refusal-costs)). `ignore_orientation`
  changes nothing here.
- **Without protection.** With `protection: false` the ask says so, and two card keys are read:
  `risky` and `is_virgin` fold into one taste, which takes
  [the roll of what she loves and dislikes](#what-she-loves-and-dislikes) before the judge.

  | `risky` | `is_virgin` | read as | before the judge |
  |---|---|---|---|
  | `love` | `false` | love | she takes it two times in three |
  | `love` | `true` | neutral | no roll: the judge decides |
  | `neutral` | `false` | neutral | no roll: the judge decides |
  | `neutral` | `true` | dislike | she turns it down two times in three |
  | `dislike` | `false` | dislike | she turns it down two times in three |
  | `dislike` | `true` | dislike | she turns it down two times in three |

  A persona who loves risk and is a virgin is read as one who is neither, and `dislike` with
  `is_virgin` goes no further down than either alone. The roll comes after the rules that refuse
  before the judge, the gate above among them, so a persona who loves risk is still refused by those.
  [Her period](#her-cycle) is not one of them: it refuses no ask without protection. A refusal by the roll costs what any refusal of the action costs; an
  accept by the roll is an accepted `sex_together` in every respect. The rest of each roll, and
  the neutral rows, go to the judge, which reads that the ask is without and decides on it: a
  persona with neither key may be answered differently without protection than with.

  For a pair that reads as compatible, [goodwill](affinity-model.md#goodwill) and the bond
  soften both halves of this. The refusal of the three `dislike` rows goes from two in three to
  `2/3 − (0.6 × max(goodwill, 0) + bond) / 2`, the bond's part `0.2` at bond tier 4 and `0.3`
  at tier 5, so it never falls below about 22 %. An ask the roll lets through, like one from a
  persona read as neutral, then takes the goodwill roll, which accepts with a chance of
  `0.6 × max(goodwill, 0)` plus `0.1`, `0.2` or `0.3` at bond tier 3, 4 or 5. A persona read as
  love keeps her two in three. An incompatible pair that asks with `ignore_orientation` gets
  neither: its rolls are the table's and the plain goodwill roll.
  `is_virgin` here is the card's value alone, as [the `erotic` tone](#when-she-wants-you) reads it:
  her first time does not end it. With protection no key is read, and the keys reach no prompt.
  With `no_contraception` among her worlds none of this applies: the ask is taken in as one with
  protection ([world rules](#world-rules)).
- **Without protection, on her period.** The taste roll runs as on any day. The goodwill roll after it
  then reads the user's [fame](affinity-model.md#fame) as well and only accepts, with a chance of
  `0.6 × max(goodwill, 0)`, plus the bond's part above, plus `0.3 × max(fame, 0)`. For an incompatible
  pair that asks with `ignore_orientation` it is `0.3 × max(goodwill, 0) + 0.3 × max(fame, 0)`.
  Goodwill or fame below 0 takes nothing off and refuses nothing. What the roll leaves goes to the judge.
- **On her ovulation day.** With protection or without, the goodwill roll accepts with three times its
  chance, at most 1: a pair at goodwill `0.2` that asks with protection is accepted 18 times in a
  hundred instead of 6. Where the chance is 0 it stays 0. A goodwill below 0 refuses as on any day, and
  fame is not read. An accepted `sex_together`, whoever accepted it, is rough: the `[user_action]` of
  her reply has one sentence after the decision,
  `对方想和你上床，你接受了。你们这次想来得粗暴、激烈一点。用你自己的话回应。`
  ([her ovulation day](#her-ovulation-day)).
- **Who leads.** `active` when given. Otherwise the turn's `user_gender` and the persona's
  `art_metadata.gender` decide: a male user with a female persona, the user leads; a female user
  with a male persona, the persona leads; in any other case, the user leads. It is resolved when
  used and never stored.
- **Words.** The action marker the history, the judge and the reply read is 想和你上床, or
  想和你上床：「{name}」 with a name; without protection it is 想和你上床，不戴套, or
  想和你上床，不戴套：「{name}」, and a roll's outcome follows it on the scene director's line
  (`[用户动作] 对方想和你上床，不戴套，这次你会答应`). With protection nothing says so. On a 1:1 chat picture `[此刻状态]` reads 和对方上床：「{name}」;
  `正在经历` and the judge's `[近期事件]` read the plain 和对方上床, and the event view's `text` is
  `null`: no act leaves the engine there.
- **Where it lives.** The action is stored on the user's message, as `custom_together`'s text is:
  `metadata.action` holds the act in plain text, `active`, `remain_clothing`,
  `ignore_orientation` and, only when it is `false`, `protection`, and no column or table holds a
  copy. The `having_sex_together` row a user's
  `sex_together` places points at that message (`message_id`), so every 1:1 picture while the
  event lasts reads the same act and clothing. A row her own `sleep_together` placed has no act
  and reads the defaults, and so does a row whose message is gone. Whatever the client sent, the
  history routes return the act as `name_base64` and custom clothing as `custom_base64`, never in
  plain text. `protection` comes back only as `false`: an ask with protection carries no such key.

**The picture.** On a 1:1 chat picture whose foreground is `having_sex_together`, the accepted
turn's own included:

- `[此刻穿着]` is her side: 什么都没穿 for full naked (with [a coat over it](#the-coat) for a
  persona who fears the cold), 半裸 for half naked, the text for custom, and for
  `remain_clothing: true` what she had on when the user asked (below);
- a `[亲密]` section follows `[对方]`, or `[此刻时段]` when there is no `[对方]`:

  ```
  [亲密]
  主动的一方：对方
  对方穿着：什么都没穿
  ```

  `主动的一方` is 角色 (the persona) or 对方 (the user); `对方穿着` is the user's side, read as
  `[此刻穿着]` reads hers. A plain `sex_together` gets the section too, with both naked and the
  default leader.

**Keeping clothes on.** `remain_clothing: true` keeps her as she was when the user asked for the
act, and `fkk: true` on the same action half undoes that:

| what she had on | her `[此刻穿着]` | with `fkk: true` |
|---|---|---|
| 什么都没穿 | 什么都没穿 | 什么都没穿 |
| [the coat line](#the-coat) | the coat line | the coat line |
| a line | that line | `{line}，解开了一半` |
| a line already half undone, or 半裸 | that line | that line |
| nothing known | 穿着衣服 | `衣服，解开了一半` |

The user's side in `[亲密]` reads 什么都没穿 when hers is naked, the coat line included, and
otherwise 穿着衣服, or
`衣服，解开了一半` with `fkk`. Without `remain_clothing: true`, `fkk` changes nothing on a
`sex_together`.

What she had on is read from the event under way at the user's message that asked:

| under way at that message | she had on |
|---|---|
| a `having_sex_together` with the defaults, or with no act to read | 什么都没穿 |
| a `having_sex_together` with clothing given per side | her side |
| a `having_sex_together` that itself had `remain_clothing: true` | what that act showed her in, through three such acts at most |
| an `asleep_together` whose ask carried `fkk` | 什么都没穿 |
| anything else, a cooldown included, or nothing | her stored outfit, when it was inside the 45-minute window at that message |

So after a swim or a naked hike she is as that action's start stored her
([the line is stored](#the-line-is-stored)), or as the steward or the user has dressed her since.
During a `doing_makeup` or `changing_clothes` that half undid her
([doing her makeup, changing clothes](#doing-her-makeup-changing-clothes)), her line is half undone
as it was shown. For a persona who fears the cold, what she had on is the coat line where she was
shown in the coat: when that is her stored outfit, or after a `having_sex_together` that had her
naked, unless an accepted `ask_strip` or `strip` took the coat off since; and after an act that
itself kept its clothes, until an `ask_strip` or `strip` accepted during that act
([the coat](#the-coat)).
Nothing is stored for the act: the turn that accepts reads the events it already holds, and every
later turn of the act's event reads the events under way at the asking message again, so the line
holds for the whole event. Her stored outfit is the one the turn reads, so an
outfit she changes into during the event shows on the turns after it. As for any act, the
picture's `inputs.clothing` records her line as shown with `clothing_source` `engine`, her stored
outfit is not written, and the wardrobe steward is not asked.

The built-in composer prompt reads it: her clothing is `[此刻穿着]`, the user's is `[亲密]`'s,
over what `[此刻状态]` would imply, and the composition follows who leads
([the composer](model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns)).
A group picture and an event message's picture hold no action and no `user_gender`: there
`having_sex_together` reads 什么都没穿 (the coat line for a persona who fears the cold) and the
plain label, with no `[亲密]`. `protection` adds
nothing to a picture: `[此刻穿着]` and `[亲密]` are as with protection, the event's label stays
和对方上床, and the composer and the wardrobe steward meet the words only where they quote the
user's row.

### The passion attribute

A together action belongs to a group; a gesture, an action that is not a together action, can
carry the passion attribute. Five do: `french_kiss`, `tease`, `lick`, `touch` and `ask_massage`,
the user asking her to give them a massage (marker 想让你帮忙按摩). None carries a field, places an
event or is a picture turn. `strip`, `kiss` and `hug_from_behind` carry no attribute; `strip` keeps
its own gate, which works the same way, and [`ask_strip`](#asking-her-to-strip) shares that
gate.

- **The gate.** One from a pair that is not romance-compatible is refused before the judge, as a
  `sex_together` is, with or without the LLM judge. [A pair at chemistry tier 5](#a-pair-at-chemistry-tier-5) is not
  refused; nothing else takes it past the gate: `ignore_orientation` is `sex_together`'s alone. The refusal drops chemistry, as the judge's would.
- **Her reply.** Accepted, her reply is a fixed moment of the `erotic` tone
  ([when she wants you](#when-she-wants-you)). Refused, or with the roll lost or a condition
  failing, it is what it is without `tones.erotic`: `emotional` for `french_kiss`, `tease` and `touch`
  while [`tones.emotional`](model-config.md#tones--chat-tones-chat-task-only) is above 0, accepted
  or refused; no tone of its own for `lick` and `ask_massage`.

### Together, in the user's own words

`custom_together` carries a `text`, 1 to 100 characters, validated as `custom`'s is
([the send route](api-reference.md#post-compchatsession_idmessagestream)). It asks her to do
that with the user. Nothing rules it out before the judge: no romance gate, no world rule and no
period roll. A refusal drops chemistry, and her reply is not `emotional`. The text reaches the
judge quoted, as `[用户动作] 对方想和你一起做一件事：「{text}」`, and stays unquoted in the user-role
history marker, `（想和你一起：{text}）`, as `custom`'s does.

Accepted, it places `custom_together` (30 minutes, every world, never told, not offline) as
every together action's event is placed: in the write that stores the answer, ending an incident
and a cooldown under way, and none inside a date. It is a general kind, so it is
[a cooldown](#the-cooldown-of-a-together-action) the scene tasks are not told of. The accepted turn is a picture turn like the others. The row's
`message_id` is the user's message that asked, where a told event's is hers, and the words live
there: the engine reads them from that row's `metadata.action.text` and stores them nowhere
else. Where the event's label is printed (`正在经历` and `[此刻状态]` on the accepted turn, a date's too) it reads
和对方一起：「{text}」.
The event view carries it as `text`. Once the message is gone, `text` is `null` and the label reads
和对方一起做一件事. The kind stays out of the story director's events: what it holds is unknown,
and its `message_id` is not her telling. It is neither one of the kinds a chemistry drop ends nor
one that holds her asks back.

### A pair at chemistry tier 5

Chemistry is scored for every pair, whatever its scopes, so a pair that is not romance-compatible
can still reach tier 5 (0.90 and above). What the user starts then reads that pair as a
romance-compatible pair at chemistry tier 3:

| rule | for that pair |
|---|---|
| the gate before the judge on `sex_together`, `body_wash_together`, `hot_tub_together`, `strip`, `ask_strip`, a passion gesture and an `ask_wear` of `lingerie` or `sexy_pajamas` | not refused: the judge decides, on the pair's own affinity |
| how far an accepted `ask_strip` goes | tier 3's rung |
| her swimsuit ([below](#what-she-wears-in-the-water)), an `ask_wear` of `swimsuit` included | the romance-compatible tier-3 row, its virgin column included |
| the sauna's ladder | tier 3's line, 身上只松松地裹着一条浴巾 |
| the towel: an `ask_wear` of `towel`, a hot spring's fallback | 身上只松松地裹着一条浴巾 |
| `fkk` on a kind with a naked [counterpart](#together-action-groups), and on `ask_wear` | half undressed |

Below tier 5 the pair is read as it is. The score is the one the turn or the picture holds
(after decay, before the turn's own deltas), read each time: an event under way is worded and
dressed by the pair as it reads on each turn, and a history row by the turn that reads it.

What she starts herself reads the scopes alone, at any chemistry: her `strip` and `streaking`
events ([gates](#gates)), her romantic choices, her asks to bed and to bathe, her offer to step
the bath up, the `erotic` tone and the name her prompt gives the relationship. So an action the gate let through at tier 5 is
no `erotic` moment when she accepts it.

### What she wears in the water

On the turn that starts one of these kinds, and for as long as a `having_sex_together`, or an
`asleep_together` whose ask carried `fkk`, lasts, the engine writes the composer's `[此刻穿着]` itself, over a group director's `clothing` and a named
`outfit`:

| the kind | `[此刻穿着]` |
|---|---|
| a naturism kind, `streaking_together` | 什么都没穿 |
| `having_sex_together` | 什么都没穿; on a 1:1 chat picture, her side of the act ([the passion group](#the-passion-group)) |
| `swimming_together`, `sunbathing_together`, `scuba_diving_together`, `surfing_together`, `windsurfing_together`, `hot_spring_together` | her swimsuit (below) |
| `hot_spring_together`, a persona whose `gender` is neither `female` nor `male` | a towel: 身上只松松地裹着一条浴巾 for a romance-compatible pair, 身上只裹着一条浴巾 otherwise |
| `sauna_together` | the sauna's ladder (below) |
| a kind the user's `fkk` leaves both naked ([the send route](api-reference.md#post-compchatsession_idmessagestream)) | 什么都没穿, over every row above |
| a kind with a naked [counterpart](#together-action-groups) that the user's `fkk` half undresses | the line it would read without `fkk`, or 衣服 when it reads none, followed by ，解开了一半; a line that is already 什么都没穿 stays |
| her own `doing_makeup` or `changing_clothes`, for any pair, makeup aside when her `decorum` is `love` ([doing her makeup, changing clothes](#doing-her-makeup-changing-clothes)) | the line she would wear without it, or 衣服 when there is none, followed by ，解开了一半; 什么都没穿, 半裸 and a line already half undone stay |

Where the line is 什么都没穿 on dry land, sunbathing aside, a persona whose `fear_cold` is `true`
wears a coat over it ([the coat](#the-coat)). In `unclothed` none of these lines is written: she
wears 什么都没穿 in every picture, with no coat, and keeps nothing into the water
([a world without clothes](#a-world-without-clothes)).

**Her swimsuit** follows `art_metadata.gender`, the pair's romance compatibility, her virginity and
the chemistry tier. A female persona of a romance-compatible pair:

| chemistry | not a virgin | a virgin |
|---|---|---|
| tier 1 (below 0.15) | `Tankini top` or `Bralette bikini`, at even odds | `navy one-piece swimsuit with name patch and a front drain flap` |
| tier 2 (0.15 to 0.35) | `Triangle bikini` | `navy one-piece swimsuit with name patch and a front drain flap` |
| tier 3 (0.35 to 0.62) | `Bandeau bikini` | `navy one-piece swimsuit with name patch and a front drain flap` |
| tier 4 (0.62 to 0.90) | `Halter bikini` | `Halter bikini` |
| tier 5, below 0.95 | `String bikini` | `String bikini` |
| 0.95 and above | 什么都没穿 | 什么都没穿 |

A male persona of a romance-compatible pair:

| chemistry | `[此刻穿着]` |
|---|---|
| tier 1 | `rash guard with board shorts` |
| tier 2 | `board shorts` |
| tier 3 | `swim trunks` |
| tier 4 | `square-cut swim trunks` |
| tier 5, below 0.95 | `swim briefs` |
| 0.95 and above | 什么都没穿 |

A pair that is not romance-compatible: `plain one-piece swimsuit` for a female persona and
`board shorts` for a male one, at any chemistry below tier 5; at tier 5, the romance-compatible
tier-3 row ([a pair at chemistry tier 5](#a-pair-at-chemistry-tier-5)). Any other `gender`, or
none: a swim writes nothing and the composer reads the
[wardrobe steward's](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) clothing when it is on; a hot spring wears a towel, loose
for a compatible pair.

**The sauna's ladder** follows the pair's romance compatibility and the chemistry tier, for any
`gender`:

| chemistry | romance-compatible | not romance-compatible |
|---|---|---|
| tier 1 | 身上只穿着一件浴袍 | 身上只穿着一件浴袍 |
| tier 2 | 身上只裹着一条浴巾 | 身上只穿着一件浴袍 |
| tiers 3 and 4 | 身上只松松地裹着一条浴巾 | 身上只裹着一条浴巾 |
| tier 5 | 什么都没穿 | 身上只松松地裹着一条浴巾 |

- **The tier-1 pick** is the action's: it is taken from the user message that asked, so her reply
  and its picture name the same garment. An accepted `ask_wear` of `swimsuit`
  picks once, for its own turn.
- **The tier** is the chemistry score's, cut as every chemistry label is; 0.95 is a line inside
  tier 5. The score is the one the picture's path holds when it composes: a chat turn's affinity
  after decay and before this turn's deltas, a group speaker's seat, an event message's decayed
  affinity.
- **A virgin** is a persona whose `is_virgin` is set and who has no `having_sex`, `just_have_sex`
  or `having_sex_together` row, ever ([persona settings](#persona-settings)): the first time with
  the user ends it. It is read only where it can change the line (a female persona, a compatible
  pair, `is_virgin` set, tier 3 or below); a failed read is logged and the card's value stands.
- **Garment names** go into the slot in English, as written above.
- **Romance-compatible** is the test `strip` uses: a chemistry axis in the scopes. A picture reads
  its request's own: the turn's `affinity_scope`, a group speaker's `member_scopes`, an event
  request's `affinity_scope`. A request that names none reads as not compatible. At chemistry
  tier 5 a pair that is not is dressed as a compatible pair at tier 3
  ([a pair at chemistry tier 5](#a-pair-at-chemistry-tier-5)).
- **Which turns.** The accepted turn, whose kind counts as under way, a date's accepted turn
  included, where the kind is her state for that turn only, and her reply to the user's yes to an ask
  of hers that placed the kind; for `having_sex_together`, and an `asleep_together` with `fkk`, every
  turn and every picture while it lasts.
- **The composer's slot and her reply.** On a 1:1 chat turn the same line is also her reply's
  outfit line, whether the turn draws or not. Her wardrobe is not touched, and the composer's audit
  row carries the clothing as sent in `inputs.clothing`. No other kind is covered, unless the user's
  `fkk` undresses it or it is her `doing_makeup` or `changing_clothes`: a body wash, a hot tub, every
  other together kind and her own `showering` and `bathing` read as "the state wins".

#### The line is stored

The picture of the turn that starts a together action stores what she is shown wearing as her
outfit, whoever dressed her: the engine's line, an outfit she kept into the water, the steward's
answer. It stores the line as shown, so the half undress of an `fkk`, [the coat](#the-coat) and a
torn fight are in it. After that turn the engine does not dress her for the kind, and `fkk`, the
coat and the tear are not applied again:

- **With the [wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) on**,
  it is asked on the next picture and reads the stored line as `[上次穿着]`. It leaves her as she is
  or changes her when the conversation has moved on, and its answer is stored in its turn.
- **With it off**, a picture that nothing else dresses takes the line the engine stored, inside the
  same 45 minutes, so she is not dressed again one picture after a naked swim. Such a picture does
  not renew the 45 minutes.
- **Her reply** carries a line the engine stored as its outfit line, steward on or off, inside the
  same 45 minutes.
- **What the user asks for wins.** An `ask_wear` or an `ask_strip` accepted during the cooldown
  dresses its picture and is what later pictures read. A swimsuit, towel, bathrobe or yukata the
  user asked for is still one after the steward has left it unchanged, so it can be kept into the
  next water ([below](#when-she-changed-first)).

A starting turn with no picture stores nothing, as an accepted `ask_wear` without one does.
`having_sex_together` and `asleep_together` store nothing: they are events under way, and her outfit
from before them stands.

#### When she changed first

When she changed for an accepted [`ask_wear`](#asking-her-to-change) just before, a wet
together action outside the naturism and passion groups, sunbathing and the sauna keep what she
changed into, in place of the engine's line above:

| she changed into (`inputs.wear`) | `swimming_together`, `sunbathing_together`, `scuba_diving_together`, `surfing_together`, `windsurfing_together` | `hot_spring_together`, `sauna_together` |
|---|---|---|
| `swimsuit` | kept | kept |
| `towel` | kept | kept |
| `bathrobe`, `yukata` | the line above | kept |
| any other style, `topless` included | the line above | the line above |

- **The read.** The turn that starts the event reads her newest picture in the 45 minutes before the
  user's message that asked. It is the read behind an accepted `topless`'s line
  ([her last picture](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in)), made at
  that message. When that picture's `inputs.wear` is one the table keeps for
  this kind and its slot is not empty, `[此刻穿着]` is that picture's clothing, verbatim, with the
  steward on or off. Otherwise the event is dressed as above. A picture taken between the change and
  the together action is the newest at that message, and without a kept `wear` the event is
  dressed as above. `topless` is not kept: a swimsuit, then `topless`, then a swim is dressed by
  the ladder.
- **The row.** An inherited picture's audit row records the clothing as sent, `clothing_source`
  `engine` and the same `wear`. The picture also stores it as her outfit, so later replies carry
  it; and a second wet event started within 45 minutes of it keeps it in turn, read from this row.
- **No message, no keep.** An event no user's message asked for, or whose message is gone, is dressed
  as above. A failed read is logged as a warning and reads as no picture.

#### The coat

A persona whose `art_metadata.fear_cold` is `true` keeps a coat over her shoulders when the engine
has her naked on dry land. Where the engine's line would be 什么都没穿, it reads:

```
身上只披着一件外套，里面什么都没穿
```

- **When.** All of these hold: `fear_cold` is `true`, whatever `fear_heat` says; her world is not
  `unclothed` ([a world without clothes](#a-world-without-clothes)); the engine's line is
  什么都没穿 because of a together action starting on this turn, a naturism kind, a streak or a kind the user's
  `fkk` leaves both naked in, or because of a `having_sex_together` or an `asleep_together` under way
  that has her naked; the event is not in water
  ([together-action groups](#together-action-groups)) and is not `sunbathing_together` or
  `sauna_together`; and no
  accepted `ask_strip` or `strip` has taken the coat off since the event started (below). So it
  comes with streaking, a naked hike, horse ride, yoga session, dance or massage, catching fish naked, with sex,
  and with a dry action `fkk` leaves both naked in; never in a swim, a dive, a surf, a windsurf, a hot spring,
  the sauna, a shower, a bath, a body wash, a hot tub or while sunbathing.
- **Not touched.** Every other line: a half-naked or custom side of a `sex_together`, the
  half-undone line `fkk` gives a compatible pair, the swim and sauna ladders, an `ask_wear`'s line,
  what an `ask_strip` or a `strip` writes outside a naked event, and her own `strip` event. Her own
  `showering`, `bathing` and `streaking` have no engine line and get none.
- **Taking it off.** An accepted `ask_strip`, at any rung, or an accepted `strip` takes the coat
  off, the turn of the action included: from then on the line, the engine's or the one stored for
  her outfit, reads 什么都没穿. The engine reads it from the accepted actions stored since the event
  started, or since the turn that stored the coat, in any of her sessions with the user; nothing is
  stored for it and nothing is reset. A refused one, or one accepted before the event started, leaves the coat
  on, and the next naked event starts with it on, except a `sex_together` with
  `remain_clothing: true` (below).
- **Kept clothes.** A `sex_together` with `remain_clothing: true` puts no coat on: it keeps what
  she had on when the user asked ([the passion group](#the-passion-group)). That is the coat line
  when she was shown in it then: it was her stored outfit, or the sex under way at that message had
  her naked in it, and no accepted `ask_strip` or `strip` had taken the coat off since. An accepted `ask_strip` or
  `strip` while the act's event is under way, the turn of the action included, takes the carried
  coat off. Only a 1:1 chat picture reads `remain_clothing`: a group picture and an event message's
  picture of `having_sex_together` put the coat on from the act's start.
- **Still naked.** The coat changes the words, not the state. Every test of whether she is naked
  reads the coat line as naked: `fkk` leaves it as it is, as it leaves 什么都没穿, and the user's
  side in `[亲密]` reads 什么都没穿 when hers is the coat line.
- **Where it shows.** Where the engine's line shows: her reply's outfit line on a 1:1 turn, the
  picture's `[此刻穿着]` (a group speaker's and an event message's picture included), and the
  picture's audit row, whose `inputs.clothing` records the coat line with `clothing_source`
  `engine` ([LLM audit](llm-audit.md#enginechat_images_events)). The turn that starts a together
  action stores it with her outfit ([the line is stored](#the-line-is-stored)); sex and sleep do not.
- **The event still says she is naked.** Only the clothing line changes. The event's label
  (和对方一起裸体爬山), the `fkk` suffix `（天体，两人都不穿衣服）` and every other line that words
  the event read as they do without the coat, for the reply, the judge, the wardrobe steward and
  the composer. The reply may read both; the coat line itself says there is nothing under the coat.
  The built-in composer prompt draws the coat open and draped over her shoulders, her body bare
  beneath, over a `[此刻状态]` that says she is naked
  ([the composer](model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns)).
- **Her last picture.** A picture in the coat is her last picture like any other: an `ask_wear` of
  `topless` right after it reads the coat line as what she had on
  ([asking her to change](#asking-her-to-change)).

### When chemistry falls, the intimate event ends

The naturism kinds but a shower and a bath, and the passion kinds (`free_diving_together`, `naked_horse_riding_together`, `naked_yoga_together`,
`naked_hiking_together`, `naked_hot_spring_together`, `naked_dancing_together`,
`naked_massaging_together`, `naked_catching_fish_together`, `body_washing_together`,
`hot_tub_together` and `having_sex_together`) end when the pair's chemistry tier falls from something the user did
after the event started. The rule reads the kind, not who asked: a row her own accepted
`sleep_together` ask placed ends the same way. `showering_together` and `bathing_together` have no
sexual meaning and are not ended this way, whoever asked for them.

- **What counts.** A chat turn's affinity write, when the turn's user message was sent after the
  event started: a refused action's tier drop is the common case. The verdict on a refused action that drops no tier, a
  refused `tip` for one, counts when it carries chemistry across a tier edge, and a turn that closes the chemistry
  [window](affinity-model.md#windows) and carries the line across a tier edge counts the same: a
  hurtful message in between shows in `warmth` and `patience` at once, and ends the event only
  when the close lowers the tier. The drop of an ask of hers that the user
  declined, when the answer came after the event started. An accepted break-up, hers or the
  user's, when landing chemistry in tier −1 carried the tier down
  ([what a break-up costs](affinity-model.md#what-a-break-up-costs)).
- **What does not.** A tier that time decay alone carried down; the turn that placed the event,
  and an earlier turn whose write lands late; a turn inside a date and a date's settlement; a drop on the bond line
  alone; a move between chemistry tier 1 and tier −1, which share a label (a fall on into tier −2
  counts); the refusal itself when her world, her period, the vehicle she rides or a `temp_work` that
  holds the front ruled it, which drops no tier (its verdict can still lower the line, as above). A shower, a bath, or a
  general, thrill or outdoor together event, a hot spring, a streak or a swim, is not ended this way.
- **The effect.** The event or the cooldown of one of these kinds ends there: its
  `ends_at` becomes the time of the write. A background and a cycle row keep running. Nothing is
  told and no message is written; from the next turn on her state block and her pictures no
  longer carry the event. The ending runs in a write of its own after the affinity write commits,
  so a crash between the two leaves the event to run to its stored end.

A client that scheduled anything on such an event's `ends_at` re-reads events after a turn
([`GET …/effects`](api-reference.md#get-v2compsessionsession_ideffects)).

### Small things in her day

Eight told incidents fill in her day. All are `short`; none takes her offline or carries a
picture, and all but `want_to_quit_job` and `streaking` fit every world ([below](#her-world));
`want_to_see_sea` is not drawn with `undersea` among her worlds ([world rules](#world-rules)):

| kind | label | category | weight | cooldown | lasts | gate | cue |
|---|---|---|---|---|---|---|---|
| `bird_encounter` | 遇到一只鸟 | `short` | 2 | 12 h | 30 min | none | `（你刚看到一只鸟停在不远处。）` |
| `ex_wants_back` | 前任来求复合 | `short` | 0.5 | 30 days | 1 h | intimacy rung 2, and the card's `is_virgin` is not `true` | `（你的前任刚来找你，说想复合。）` |
| `want_to_quit_job` | 想辞职 | `short` | 1 | 7 days | 1 h | `employed` is not `"free"` | `（你刚冒出想辞职的念头。）` |
| `pondering_life` | 在思考人生 | `short` | 2 | 48 h | 1 h | none | `（你刚一个人发呆，在想人生的事。）` |
| `streaking` | 刚裸奔了一圈 | `short` | 0.5 | 30 days | 30 min | intimacy rung 3, a romance-compatible pair | `（你刚一时兴起，脱光了跑了一圈。）` |
| `want_to_see_sea` | 想去看海 | `short` | 2 | 72 h | 1 h | her world is not `undersea` ([world rules](#world-rules)) | `（你现在很想去看海。）` |
| `want_hot_spring` | 想去泡温泉 | `short` | 1 | 72 h | 1 h | none | `（你现在很想去泡温泉。）` |
| `want_sauna` | 想去洗桑拿 | `short` | 1 | 72 h | 1 h | none | `（你现在很想去洗桑拿。）` |

The cue states the fact and the details are hers: which bird, what the ex said, what she does
about the job. A high `outing` weighs `want_to_see_sea` twice
([below](#1-needs-weight-the-kind-pick)), and `sea_activities` weighs it 3 times for `love` and a
third for `dislike` ([persona settings](#persona-settings)); `hygienic` scales `want_hot_spring` and `want_sauna`
with the shower and the bath, and `fear_heat` weighs both a third ([persona settings](#persona-settings)). One thing leads to another: her ex texting or a
breakup makes the ex likelier to want her back, a scolding from someone above her or a client, or a work call, makes her want to
quit; a breakup, wanting to quarrel or the wish to quit sets her thinking about her life, and that makes
her want to see the sea ([follow-on factors](#follow-on-factors)). In hospital or after surgery
she meets no bird and does not streak; the wants and the thoughts come there too.

`streaking` carries adult themes, like `strip`: `sex_addict` scales it as it scales
`sudden_desire`, and a caller that serves those only to some users disallows it.

### Conflict, by target

Thirteen told incidents say who the other side is: the user (only `want_quarrel`), a stranger, someone above her, or a client. Wanting to quarrel has not happened yet: she is holding it in. Being told off, hitting and being hit have. None has a gate, takes her offline or carries a picture, and all fit every world ([below](#her-world)). Each is told in the `emotional` tone ([how she tells it](#how-she-tells-it)), as is `got_bumped`.

| kind | label | category | weight | cooldown | lasts | place | cue |
|---|---|---|---|---|---|---|---|
| `want_quarrel` | 想跟对方吵架 | `short` | 0.25 | 48 h | 1 h | neutral | `（你现在心里憋着火，很想跟对方吵一架。）` |
| `want_quarrel_stranger` | 想跟路人吵架 | `short` | 0.25 | 48 h | 1 h | outdoor | `（你刚在外面被一个路人惹到了，很想跟那人吵一架。）` |
| `want_quarrel_superior` | 想跟上级吵架 | `short` | 0.25 | 48 h | 1 h | indoor | `（你现在对上级憋着火，很想跟上级吵一架。）` |
| `want_quarrel_client` | 想跟客户吵架 | `short` | 0.25 | 48 h | 1 h | indoor | `（你现在对一个客户憋着火，很想跟那个客户吵一架。）` |
| `scolded_by_stranger` | 被路人骂了 | `short` | ⅓ | 72 h | 1 h | outdoor | `（你刚在外面被一个路人骂了一顿。）` |
| `scolded_by_superior` | 被上级骂了 | `short` | ⅓ | 72 h | 1 h | indoor | `（你刚被上级骂了一顿。）` |
| `scolded_by_client` | 被客户骂了 | `short` | ⅓ | 72 h | 1 h | indoor | `（你刚被一个客户骂了一顿。）` |
| `hit_stranger` | 打了路人 | `short` | ⅙ | 14 days | 1 h | outdoor | `（你刚动手打了一个路人。）` |
| `hit_superior` | 打了上级 | `short` | ⅙ | 14 days | 1 h | indoor | `（你刚动手打了上级。）` |
| `hit_client` | 打了客户 | `short` | ⅙ | 14 days | 1 h | indoor | `（你刚动手打了一个客户。）` |
| `got_hit_by_stranger` | 被路人打了 | `mid` | ⅙ | 14 days | 4 h | outdoor | `（你刚被一个路人打了。）` |
| `got_hit_by_superior` | 被上级打了 | `mid` | ⅙ | 14 days | 4 h | indoor | `（你刚被上级打了。）` |
| `got_hit_by_client` | 被客户打了 | `mid` | ⅙ | 14 days | 4 h | indoor | `（你刚被一个客户打了。）` |

The cue states the fact and the details are hers: what was said, why she is angry, what the blow was over. A quarrel with the user has no intimacy gate and no effect of its own on affinity or the cold war: her message opens it, and the user's replies are judged like any other turn.

Wanting to quarrel makes `pondering_life` likelier, and being told off by someone above her or a client makes `want_to_quit_job` likelier; being hit makes `unwell` likelier, and is what lets a persona of `normal` health draw it ([follow-on factors](#follow-on-factors)). In hospital or after surgery `want_quarrel_stranger`, `scolded_by_stranger` and the six kinds of hitting and being hit are ruled out ([above](#one-incident-and-one-background-at-a-time)).

Three persona keys weigh them ([persona settings](#persona-settings)): `employed` the eight kinds that name someone above her or a client, `outdoorsy` the outdoor and indoor ones by their place ([outdoors or in](#outdoors-or-in)), and `moody` all thirteen. A family's kinds split its weight, which adds up to 1 for wanting to quarrel and for being told off and to ½ for hitting and for being hit. `employed` and `outdoorsy` reach only some of a family's targets, so a persona that sets them has the family weigh more or less than that. With `outdoorsy` neutral and `moody` unset:

| family | `free` | `part_time` | `full_time` |
|---|---|---|---|
| wanting to quarrel | 0.67 | 1 | 2 |
| being told off | 0.56 | 1 | 2.33 |
| hitting, being hit | 0.28 | 0.5 | 1.17 |

### Getting lost, her habits and sex

Six more told incidents. All are `short`; none takes her offline or carries a picture, and all
fit every world ([below](#her-world)):

| kind | label | category | weight | cooldown | lasts | gate | cue |
|---|---|---|---|---|---|---|---|
| `got_lost` | 迷路了 | `short` | 3 | 48 h | 1 h | a `short_trip`, `long_trip`, `hometown_visit` or `traveling_together` under way | `（你刚迷了路，找不到要去的地方。）`; during `traveling_together`, `（你们一起出来玩，刚迷了路。）` |
| `drinking` | 在喝酒 | `short` | 2 | 12 h | 30 min | `alcoholic` is `true` | `（你正在喝酒。）` |
| `smoking` | 在抽烟 | `short` | 2 | 12 h | 30 min | `smoking` is `true` | `（你正在抽烟。）` |
| `smoking_weed` | 在抽大麻 | `short` | 2 | 12 h | 30 min | `drug` is `true` | `（你正在抽大麻。）` |
| `just_have_sex` | 刚做完爱 | `short` | 1 | 48 h | 30 min | intimacy rung 3 | `（你刚和人做完爱。）` |
| `masturbating` | 自慰中 | `short` | 1 | 24 h | 30 min | `sex_addict` is `true`, and intimacy rung 3 | `（你正在自慰。）` |

`got_lost` needs a background ([above](#one-incident-and-one-background-at-a-time)):
on her own trips its cue opens with the trip's state, as any incident drawn during a background
does (`（你正在短途旅行。你刚迷了路，找不到要去的地方。对方当时不在场，还不知道这件事。你拿起手机，想跟对方说说。）`); on the trip with the user it is
the two of them who are lost, and the cue does not say the user was not there
([how she tells it](#how-she-tells-it)). `lucky` weighs it a third with `true` and 3 times with `false`
([persona settings](#persona-settings)).

The habit kinds follow the habit keys ([persona settings](#persona-settings)): she drinks,
smokes or smokes weed only if her card says she does, and a high `indulgence` weighs each of the
three 3 times ([below](#1-needs-weight-the-kind-pick)). Coffee, good food and milk tea have no event.

`just_have_sex` is sex in her life, told afterwards: who it was with is hers to say. It reads
only the rung, with no romance-compatibility check. `having_sex`, the offline stretch she
explains afterwards, is drawn only for a persona whose `sex_addict` is `true`; any other persona
has only `just_have_sex`, from rung 3. `sex_addict` weighs `just_have_sex` 3 times or a third, as
it does `sudden_desire`; while she is a virgin it weighs a fifth, as `having_sex` does, and the
first row of either kind, or of `having_sex_together`, ends her virginity ([persona settings](#persona-settings)). Her ex texting, sudden desire and her undressing make it likelier, and it makes a
pregnancy scare likelier, as `having_sex` does; sudden desire makes `masturbating` likelier
too ([follow-on factors](#follow-on-factors)).

In hospital or after surgery she does not drink, smoke, smoke weed or have sex, and she is on
no trip to get lost on; she can still masturbate. On the trip with
the user she does not draw `just_have_sex`: she is away with the user.

`just_have_sex` and `masturbating` carry adult themes; a caller that serves those only to some
users disallows them.

### Missing her ride

| kind | label | category | weight | cooldown | lasts | gate | cue |
|---|---|---|---|---|---|---|---|
| `missed_ride` | 没赶上车 | `short` | 3 | 48 h | 1 h | a `business_trip`, `short_trip`, `long_trip`, `hometown_visit` or `traveling_together` under way | `（你刚没赶上车。）`; during `traveling_together`, `（你们一起出来玩，刚没赶上车。）` |

Told, never offline, no picture, every world (a carriage is a ride too). Unlike `got_lost`, a
business trip counts. `lucky` weighs it as it weighs `got_lost` and `got_bumped`: a third with
`true`, 3 times with `false`.

### Using the toilet

| kind | label | category | weight | cooldown | lasts | gate | cue |
|---|---|---|---|---|---|---|---|
| `using_toilet` | 上厕所中 | `short` | 1 | 12 h | 30 min | she is not a machine ([persona settings](#persona-settings)), and her world is not `no_toilets` ([world rules](#world-rules)) | `（你正在上厕所。）` |

Told, never offline, no picture, every world but `no_toilets`, no intimacy gate. She keeps replying. It is an
indoor kind, so `outdoorsy` scales it ([below](#outdoors-or-in)); no background rules it out, no
event makes it likelier and no needs factor touches it.

### Doing her makeup, changing clothes

| kind | label | category | weight | cooldown | lasts | gate | world | cue |
|---|---|---|---|---|---|---|---|---|
| `doing_makeup` | 在化妆 | `short` | 2 | 24 h | 30 min | `art_metadata.gender` is `"female"` | every | `（你正在化妆。）`; during `traveling_together`, `（你们一起出来玩，正在化妆。）` |
| `changing_clothes` | 在换衣服 | `short` | 2 | 12 h | 30 min | `art_metadata.gender` is `"female"` | every world but `unclothed` | `（你正在换衣服。）`; during `traveling_together`, `（你们一起出来玩，正在换衣服。）` |

Both are told, never offline, carry no picture on their own message and are not told in the
`emotional` tone. During her own background the cue opens with the background, as every
incident's does. Both are indoor kinds, so `outdoorsy` scales them ([outdoors or
in](#outdoors-or-in)); no background rules them out, a hospital included, no event makes either
likelier and no needs factor touches them. `changing_clothes` fits a world as `strip` does: every
world but `unclothed` ([a world without clothes](#a-world-without-clothes)).

**Half undone in every picture.** While either is her foreground, she is half undressed, as in an
event the user's `fkk` half undresses: her clothing line in the picture's `[此刻穿着]` and
in her reply's outfit line is the line she would otherwise wear followed by `，解开了一半`, or
`衣服，解开了一半` when there is none; 什么都没穿, 半裸 and a line already half undone stay as they
are. It holds on a 1:1 turn, a group speaker's turn and a message she sends on her own. It reads no
pair: compatible or not, at every chemistry tier, she is half undone. The rows store no `fkk`, and
`[此刻状态]`, `正在经历` and the judge read the plain label (在化妆, 在换衣服), with no fkk suffix.
What a picture stores as her outfit, its audit `inputs.clothing` and the scene state keep the line
itself, as for every `fkk`.

- **`decorum`.** A persona whose `art_metadata.decorum` is `love` is not half undone while
  `doing_makeup` is under way: she is dressed as she would be with no event. `changing_clothes`
  undoes her whatever `decorum` says; `neutral`, `dislike` and absent change neither.
- **The turn rules** of an event's `fkk` hold. On a turn an accepted `ask_wear` dresses, the ask's
  own `fkk` decides, and the incident does not; on a turn a passion act dresses, the half undress
  does not apply.
  Starting a together action ends the incident, and the half undress with it. A `sex_together`
  with `remain_clothing: true` asked while one of the two has her half undone keeps her as she was,
  half undone ([the passion group](#the-passion-group)).
- **`unclothed`.** She wears 什么都没穿 there, and nothing undoes it
  ([a world without clothes](#a-world-without-clothes)).

### Rain and snow

| kind | label | category | weight | cooldown | lasts | gate | cue |
|---|---|---|---|---|---|---|---|
| `raining` | 外面在下雨 | `short` | 2 | 24 h | 1 h | her world is not `undersea` | `（外面下雨了。）`; during `traveling_together`, `（你们一起出来玩，外面下雨了。）` |
| `thundering` | 外面在打雷 | `short` | 2 | 24 h | 30 min | her newest event, of any kind, is `raining`, and it ended no more than 1 hour before the draw | `（外面打雷了。）`; during `traveling_together`, `（你们一起出来玩，外面打雷了。）` |
| `snowing` | 外面在下雪 | `short` | 1 | 48 h | 1 h | the month on her clock is December, January or February | `（外面下雪了。）`; during `traveling_together`, `（你们一起出来玩，外面下雪了。）` |

Told, never offline, no picture, every world but `undersea`, no intimacy gate, and not told in the `emotional`
tone. All three are neutral, neither outdoor nor indoor, so `outdoorsy` leaves them alone
([outdoors or in](#outdoors-or-in)). No background rules them out: she sees the rain from a
hospital window too, and the cue opens with the background as every incident's does:
`（你正在住院。外面下雨了。）`. No event makes rain or snow likelier, and no needs factor touches
any of the three.

**Thunder follows rain.** A draw never happens while an incident is under way, and `raining` is
one, so thunder comes only when rain has just ended and is still her newest event. Inside that
hour `raining` is a live prior of `thundering`, which then weighs 6 ([follow-on
factors](#follow-on-factors)). Naming `thundering` in the caller's `kinds` does not lift its gate.
It has no season.

**Snow has a season.** `snowing` is drawn only in December, January and February on her clock:
`art_metadata.timezone`, else the request's `user_timezone`, else `Asia/Singapore`. In any other
month it is not eligible, whatever the caller's `kinds` says. The engine does not know her
hemisphere or her climate, so a persona in the southern hemisphere or the tropics gets snow in
those months too. `raining` has no season.

**Where the rain never stops.** In `always_raining`, `raining` weighs 3 times within `short` and
`snowing` is never drawn, in any month and whatever the caller's `kinds` says
([world rules](#world-rules)). Its cooldown and length are as anywhere, and thunder follows it as
anywhere.

**Under the sea there is no weather.** With `undersea` among her worlds none of the three is drawn,
in any month and whatever the caller's `kinds` says ([world rules](#world-rules)).

### An idea, and creating

| kind | label | category | weight | cooldown | lasts | place | cue |
|---|---|---|---|---|---|---|---|
| `flash_of_inspiration` | 灵光一闪 | `short` | 2 | 24 h | 30 min | neutral | `（你突然灵光一闪，有了个点子。）`; during `traveling_together`, `（你们一起出来玩，你突然灵光一闪，有了个点子。）` |
| `creating` | 在创作 | `short` | 2 | 24 h | 1 h | indoor | `（你正在创作。）`; during `traveling_together`, `（你们一起出来玩，你正在创作。）` |

Both are told, never offline, carry no picture on their own message, fit every world, have no gate
and are not told in the `emotional` tone. During her own background the cue opens with the
background, as every incident's does: `（你正在短途旅行。你正在创作。）`. The cue states the fact and
the details are hers: what the idea is, what she is making. `creating` is an indoor kind, so
`outdoorsy` scales it ([outdoors or in](#outdoors-or-in)); no background rules either out, a
hospital included, and no needs factor touches them.

**An idea leads to the work.** A live `flash_of_inspiration` makes `creating` weigh 3 times
([follow-on factors](#follow-on-factors)). It is no gate: `creating` is drawn on its own too.

**A world of artists.** In `artists` both kinds weigh 3 times within `short`
([world rules](#world-rules)), so a `creating` drawn there while an idea is live weighs 18.

### Television, radio and the paper

| kind | label | category | weight | cooldown | lasts | place | cue |
|---|---|---|---|---|---|---|---|
| `watching_tv` | 在看电视 | `short` | 2 | 12 h | 1 h | indoor | `（你正在看电视。）` |
| `listening_to_radio` | 在听广播 | `short` | 2 | 24 h | 30 min | neutral | `（你正在听广播。）` |
| `reading_newspaper` | 在看报纸 | `short` | 1 | 24 h | 30 min | neutral | `（你正在看报纸。）` |

All three are told, never offline, carry no picture on their own message, have no gate and are not
told in the `emotional` tone. They are states, so no cue closes with the sentences that say the
user was not there ([how she tells it](#how-she-tells-it)), and none has a cue of its own during
`traveling_together`. During her own background the cue opens with the background, as every
incident's does: `（你正在住院。你正在看电视。）`. The cue states the fact and the details are hers:
what is on, which station, what the paper says. `watching_tv` is an indoor kind, so `outdoorsy`
scales it ([outdoors or in](#outdoors-or-in)); no background rules any of them out and no needs
factor touches them.

**Bound to a world.** Each is drawn only in a world that has it, as `gaming` is
([her world](#her-world)): television where video games are, and in `atompunk`; radio where
television is, and in the worlds of the radio age, the wasteland and `frozen`; newspapers in the `modern`
and `nature` classes but for `frozen` and `drowned_world`, and in `steampunk` and `atompunk`.
The table of every world is under [her world](#her-world).

**In hospital.** A live `hospitalized` or `post_surgery` makes each of the three weigh 3 times, as
it does `reading` and `gaming` ([follow-on factors](#follow-on-factors)).

**The card keys.** `tv` weighs `watching_tv` and `radio` weighs `listening_to_radio`, 3 times for
`love` and a third for `dislike` ([persona settings](#persona-settings)). No key reads
`reading_newspaper`: `reading` is about books.

### Wanting the water

| kind | label | category | weight | cooldown | lasts | place | cue |
|---|---|---|---|---|---|---|---|
| `want_to_play_water` | 想去玩水 | `short` | 1 | 72 h | 1 h | outdoor | `（你现在很想去玩水。）` |
| `want_to_swim` | 想去游泳 | `short` | 1 | 72 h | 1 h | neutral | `（你现在很想去游泳。）` |

Both are told, never offline, carry no picture on their own message, have no gate and are not told
in the `emotional` tone. They are wishes, as `want_to_see_sea` is: no cue closes with the sentences
that say the user was not there, and neither has a cue of its own during `traveling_together`.
Both fit every world, `undersea` included, and read no need. `want_to_play_water` is an outdoor
kind, so `outdoorsy` scales it ([outdoors or in](#outdoors-or-in)); no background rules either
out, a hospital included.

`water` weighs both 3 times for `love` and a third for `dislike`
([persona settings](#persona-settings)). Nothing follows from the wish: no event makes either
likelier, and she makes no ask because of one.

### On the move

Eight `mid` kinds say how she is travelling. Each is drawn only while a trip is under way:

| kind | label | weight | cooldown | lasts | world | cue | during `traveling_together` |
|---|---|---|---|---|---|---|---|
| `on_a_boat` | 在船上 | 1 | 48 h | 1–2 h | every | `（你正在坐船。）` | `（你们一起出来玩，正在坐船。）` |
| `on_a_cruise` | 在游轮上 | 1 | 48 h | 2–4 h | bound (below) | `（你正在游轮上。）` | `（你们一起出来玩，正在游轮上。）` |
| `on_a_bus` | 在坐大巴 | 1 | 48 h | 2–4 h | bound (below) | `（你正在坐大巴。）` | `（你们一起出来玩，正在坐大巴。）` |
| `on_a_train` | 在坐火车 | 1 | 48 h | 2–4 h | bound (below) | `（你正在坐火车。）` | `（你们一起出来玩，正在坐火车。）` |
| `on_a_plane` | 在飞机上 | 1 | 48 h | 2–4 h | bound (below) | `（你正在飞机上。）` | `（你们一起出来玩，正在飞机上。）` |
| `driving` | 在开车 | 1 | 48 h | 1–3 h | bound (below) | `（你正在开车。）` | `（你们一起出来玩，正开车在路上。）` |
| `on_a_taxi` | 在出租车上 | 1 | 48 h | 1 h | bound (below) | `（你正在出租车上。）` | `（你们一起出来玩，正在出租车上。）` |
| `on_a_carriage` | 在马车上 | 1 | 48 h | 1–3 h | bound (below) | `（你正在马车上。）` | `（你们一起出来玩，正在马车上。）` |

Any trip counts, a `business_trip` included, except for `on_a_cruise`, which comes up only on a
`short_trip`, `long_trip`, `hometown_visit` or `traveling_together`. During her own trip the cue
opens with the trip: `（你正在短途旅行。你正在坐火车。）`. All eight are told, never offline, carry no picture and are
outdoor; none has a gate beyond the trip, and each keeps its own cooldown, so a train can follow
a plane on one trip. Being `mid`, each can be named in `prefer_events`.

**A together action while she rides.** While one of the eight is her foreground event, a together
action is refused before the judge, at no cost (no tier drops, as with a refusal her period rules),
and never replaces the ride. Two are left to the judge, who knows where she is: `sex_together` and
`custom_together`. Accepted, the event is written beside the ride for one second and ends nothing:
she stays on the vehicle, which is still what her reply and her picture read, while her history
holds the act (her first time, the weighting of a `pregnancy_scare`, what the act does to her
needs). `on_the_way` and `on_the_road` name no vehicle and are interrupted as any other incident is.

The eight are [middle-ground](#the-middle-ground) kinds that never step back: they are drawn only
on a trip, and a ride that outlasts its trip keeps the front and this rule. With a background
under way the same rule guards a `temp_work` in front, which also holds back a date and some of
her asks ([the middle ground](#the-middle-ground)).

They take the place of `on_the_road` for a `modern` persona: the first six together weigh what
`on_the_road` weighed on a leisure trip, and five sixths of it on a business trip, and the taxi
comes on top of that. Which of them she draws is her world's ([her world](#her-world)). Beside
`on_a_boat`, which fits every world, she travels by:

- `modern`, `cyberpunk`, `video_game`, `space`, `deep_space`, `mecha_war`, `communist_utopia`, `wartime_spy`,
  `rebuilding`, `outbreak`, `boom_years`, `beastfolk_town`, and each premise alone but `ancient`
  and `nature`: the six vehicles of a `modern` persona (`on_a_cruise`, `on_a_bus`, `on_a_taxi`,
  `on_a_train`, `on_a_plane`, `driving`);
- `upheaval`, `great_depression`: those six and `on_a_carriage`;
- `nature`, `steppe`, `seaside` and `dream`: those six, `on_the_road` and `on_a_carriage`;
- `monster_trainer`: `on_the_road` and those six but `on_a_plane`;
- `remote_island`: `on_the_road`, `on_a_cruise`, `on_a_bus`, `on_a_taxi`, `driving`;
- `wild_west`: `on_the_road`, `on_a_carriage`, `on_a_cruise`, `on_a_train`;
- `steampunk`, `atompunk`, `industrial_revolution`: `on_a_train`, `on_a_cruise`,
  `on_a_carriage`;
- `digital`: `on_a_train`, `driving`;
- `wasteland`, `frozen`: `on_the_road`, `driving`;
- `drowned_world`: `on_a_cruise`;
- `last_train`: `on_a_train`;
- `wizard_school`: `on_the_road`, `on_a_carriage`, `on_a_train`;
- `paleolithic`, `dawn_of_creation`, `rainforest`, `dinosaur_age`: `on_the_road`;
- every other world of the `fantasy` class, and `ancient` alone: `on_the_road`, `on_a_carriage`.

Each kind keeps its own weight: nothing is rescaled to make one world's rides add up to
another's.

**Carsick.** For a persona whose `carsick` is `true`, the cue of `on_a_bus`, `on_a_taxi` and
`on_a_carriage` closes with one more sentence inside the brackets, `你晕车了，有点难受。`:
`（你正在坐大巴。你晕车了，有点难受。）`, on her own trip
`（你正在短途旅行。你正在坐大巴。你晕车了，有点难受。）`, and during `traveling_together`
`（你们一起出来玩，正在坐大巴。你晕车了，有点难受。）`. No other kind's cue reads the key, not
`driving`, `on_a_train`, `on_a_plane`, `on_a_boat`, `on_a_cruise`, `on_the_road` or `missed_ride`,
nor any together action. The label and the weight do not change: she rides as often, and she is
not sick at the wheel.

### Her world

`art_metadata.setting` says which world she lives in, one of eighty-four words; `modern` is the
default, and what any other value reads as. **The world only decides which setting she lives in.**
No word is a country, a region or a city of today, and a finer worldview is written in the card's
`backstory` or in the [World system's worldview](world-system.md#worldview): a character of today
is `modern`, or `nature`, `steppe` or `seaside` when she lives off the land, with the place in her
`backstory` and her clock in `timezone`. Fifty-seven of the words are places and twenty-seven are
premises ([several worlds](#several-worlds)). What each world is is in
[the character card](eros-character/eros-character-v2.0.md#the-worlds). `setting` may also be an
array of those words, up to five places and eight premises: she then lives in all of them at once
([several worlds](#several-worlds)). The rest of this section, down to that heading, is said of a
card that names one world.

Thirty-three kinds are bound to a world:

- **the modern kinds:** `police_encounter`, `showering`, `taking_selfie`, `gaming`,
  `watching_show`, `business_trip`, `hospitalized`, `post_surgery`, `temp_work`,
  `want_to_quit_job`, `on_a_cruise`, `on_a_bus`, `on_a_taxi`, `on_a_train`, `on_a_plane`,
  `driving`, `saw_bag`, `saw_clothes`, `out_shopping`, `admiring_art`, `cycling_together`,
  `disco_together`, `hot_tub_together`, `house_viewing_together`, `on_high_speed_rail_together`,
  `at_internet_cafe_together`;
- **the three media kinds:** `watching_tv`, `listening_to_radio`, `reading_newspaper`;
- **the other four:** `on_the_road`, `on_a_carriage`, `fighting_together`, `car_buying_together`.

`strip`, `streaking` and `changing_clothes` fit every world but `unclothed`
([a world without clothes](#a-world-without-clothes)). Every other kind fits every world. A kind
that is not on her world's list is never drawn for her, whatever the request's `kinds` or her
`prefer_events` say.

**Five classes.** Each world belongs to a class, and the class carries the part of the list its
worlds share:

| class | rule | worlds | base list |
|---|---|---|---|
| `modern` | from the Industrial Revolution on, the Industrial Revolution included | twelve places: `modern`, `monster_trainer`, `industrial_revolution`, `communist_utopia`, `dream`, `wartime_spy`, `upheaval`, `rebuilding`, `outbreak`, `boom_years`, `great_depression`, `beastfolk_town`; and twenty-five premises: `unclothed`, `technocracy`, `alien_arrival`, `uncanny_powers`, `artists`, `philosophers`, `economists`, `eternal_night`, `eternal_day`, `survival_crisis`, `crime_city`, `police_state`, `penguin_rule`, `time_currency`, `drinkers`, `eros_first`, `no_underwear`, `no_outerwear`, `leaf_clothes`, `no_firearms`, `always_raining`, `no_toilets`, `undersea`, `no_contraception`, `jianghu` | the modern kinds, the three media kinds, `car_buying_together` |
| `fantasy` | fantasy, and every age before the Industrial Revolution; the ancient worlds are a literary antiquity that borrows the backdrop, not a historical reconstruction | twenty-nine places: `fantasy`, `medieval`, `renaissance`, `age_of_discovery`, `mmorpg`, `ancient_rome`, `ancient_greece`, `ancient_egypt`, `paleolithic`, `shang`, `battle_maidens`, `wizard_school`, `dawn_of_creation`, `dark_age`, `rainforest`, `harmony`, `body_cult`, `arabian_nights`, `ninja_village`, `fairy_tale`, `vikings`, `vedic`, `mesopotamia`, `dinosaur_age`, `atlantis`, `slave_feudal`, `silk_road`, `mesoamerica`, `land_of_the_dead`; and the premise `ancient` | `on_the_road`, `on_a_carriage`, `fighting_together` |
| `scifi` | science fiction and steampunk, the wasteland included | `wasteland`, `steampunk`, `space`, `last_train`, `atompunk`, `deep_space`, `mecha_war` | `police_encounter`, `showering`, `watching_show`, `business_trip`, `hospitalized`, `post_surgery`, `temp_work`, `want_to_quit_job`, `on_a_cruise`, `on_a_train`, `saw_bag`, `saw_clothes`, `out_shopping`, `admiring_art`, `cycling_together`, `house_viewing_together`, `on_a_carriage`, `car_buying_together` |
| `cyber` | cyberpunk, and the world inside a video game | `cyberpunk`, `digital`, `video_game` | the modern kinds, `watching_tv`, `listening_to_radio`, `fighting_together`, `car_buying_together` |
| `nature` | life lived off the land: farming, herding, fishing, hunting and forestry carry it. It may have modern technology, be touched by fantasy or come after a collapse, and on the whole it is close to modern | six places: `steppe`, `drowned_world`, `frozen`, `seaside`, `remote_island`, `wild_west`; and the premise `nature` | the modern kinds without `disco_together`, `hot_tub_together`, `on_high_speed_rail_together`, `admiring_art` and `house_viewing_together`; the three media kinds, `on_the_road`, `on_a_carriage`, `car_buying_together` |

An absent or unknown `setting` reads as `modern`, so its class is `modern`. The class follows from
`setting` alone: it is not a card key and it is not on the wire. It reaches no prompt either, but
for the nature class, whose places and premise carry two effects ([world rules](#world-rules)). A
world before industry is in the `fantasy` class whatever its spirit: `rainforest`, `paleolithic`,
`dawn_of_creation`, `vikings` and `dinosaur_age` are not of the nature class, whose list has phones
and planes. `ancient` and `nature` are premises: their class writes the list each has alone, and
the list each gives when no place is among her worlds ([several worlds](#several-worlds)).

**Each world's list** is its class's base list, plus the kinds it adds, minus the kinds it
removes. `dream` alone is not written this way: it has all thirty-three.

| world | adds | removes |
|---|---|---|
| `modern`, `technocracy`, `alien_arrival`, `artists`, `philosophers`, `economists`, `eternal_night`, `eternal_day`, `survival_crisis`, `beastfolk_town`, `police_state`, `penguin_rule`, `time_currency`, `drinkers`, `eros_first`, `no_underwear`, `no_outerwear`, `leaf_clothes`, `no_firearms`, `always_raining`, `no_toilets`, `undersea`, `no_contraception` |  |  |
| `monster_trainer` | `on_the_road`, `fighting_together` | `on_a_plane` |
| `industrial_revolution` | `on_a_carriage` | `taking_selfie`, `gaming`, `at_internet_cafe_together`, `on_a_bus`, `on_a_taxi`, `on_a_plane`, `driving`, `disco_together`, `hot_tub_together`, `on_high_speed_rail_together`, `watching_tv`, `listening_to_radio` |
| `communist_utopia` |  | `police_encounter`, `saw_bag`, `saw_clothes`, `out_shopping`, `house_viewing_together`, `want_to_quit_job`, `car_buying_together` |
| `wartime_spy` | `fighting_together` | `taking_selfie`, `gaming`, `at_internet_cafe_together`, `disco_together`, `hot_tub_together`, `on_high_speed_rail_together`, `watching_tv` |
| `unclothed` |  | `saw_clothes` |
| `upheaval`, `great_depression` | `on_a_carriage` | what `wartime_spy` removes |
| `rebuilding` |  | what `wartime_spy` removes |
| `uncanny_powers`, `outbreak`, `crime_city`, `jianghu` | `fighting_together` |  |
| `boom_years` |  | `taking_selfie` |
| `fantasy`, `battle_maidens`, `dark_age`, `ninja_village`, `vikings` |  |  |
| `ancient`, `medieval`, `harmony`, `fairy_tale`, `vedic`, `slave_feudal`, `mesoamerica`, `land_of_the_dead` | `watching_show` |  |
| `renaissance` | `watching_show`, `business_trip`, `temp_work`, `want_to_quit_job`, `saw_bag`, `saw_clothes`, `out_shopping`, `admiring_art`, `house_viewing_together` |  |
| `age_of_discovery`, `silk_road` | what `renaissance` adds |  |
| `mmorpg` | `watching_show`, `saw_bag`, `saw_clothes`, `out_shopping` |  |
| `ancient_rome`, `ancient_greece`, `ancient_egypt`, `body_cult`, `arabian_nights`, `mesopotamia` | what `renaissance` adds, and `showering` |  |
| `paleolithic`, `dawn_of_creation`, `rainforest`, `dinosaur_age` |  | `on_a_carriage` |
| `shang` | `watching_show`, `showering` |  |
| `wizard_school` | `on_a_train`, `watching_show`, `saw_bag`, `saw_clothes`, `out_shopping`, `showering` |  |
| `atlantis` | what `renaissance` adds, and `showering` | `fighting_together` |
| `wasteland` | `driving`, `on_the_road`, `fighting_together`, `listening_to_radio` | every kind of the base but `cycling_together` and `car_buying_together` |
| `steampunk` | `reading_newspaper` |  |
| `atompunk` | `watching_tv`, `listening_to_radio`, `reading_newspaper` |  |
| `space` | `taking_selfie`, `gaming`, `at_internet_cafe_together`, `on_a_bus`, `on_a_taxi`, `on_a_plane`, `driving`, `disco_together`, `hot_tub_together`, `on_high_speed_rail_together`, `fighting_together`, `watching_tv`, `listening_to_radio` | `on_a_carriage` |
| `last_train` | `fighting_together` | `business_trip`, `on_a_cruise`, `saw_bag`, `saw_clothes`, `out_shopping`, `admiring_art`, `cycling_together`, `house_viewing_together`, `on_a_carriage`, `car_buying_together` |
| `deep_space`, `mecha_war` | what `space` adds | `on_a_carriage` |
| `cyberpunk`, `video_game` |  |  |
| `digital` |  | `hospitalized`, `post_surgery`, `on_a_cruise`, `on_a_bus`, `on_a_taxi`, `on_a_plane`, `saw_bag`, `saw_clothes`, `out_shopping`, `admiring_art`, `cycling_together`, `house_viewing_together` |
| `steppe`, `nature`, `seaside` |  |  |
| `drowned_world` | `fighting_together` | every kind of the base but `on_a_cruise` |
| `frozen` | `fighting_together` | every kind of the base but `driving`, `cycling_together`, `on_the_road`, `car_buying_together` and `listening_to_radio` |
| `remote_island` |  | `on_a_plane`, `on_a_train`, `business_trip`, `on_a_carriage` |
| `wild_west` | `fighting_together` | `taking_selfie`, `gaming`, `at_internet_cafe_together`, `on_a_bus`, `on_a_taxi`, `on_a_plane`, `driving`, `watching_tv`, `listening_to_radio` |

So `drowned_world` has `on_a_cruise` and `fighting_together` and nothing else of the thirty-three,
`frozen` has `cycling_together`, `driving`, `on_the_road`, `car_buying_together`,
`listening_to_radio` and `fighting_together`, the list `wasteland` has, and `last_train` has `police_encounter`, `showering`, `watching_show`,
`hospitalized`, `post_surgery`, `temp_work`, `want_to_quit_job`, `on_a_train` and
`fighting_together`. `nature`, `steppe` and `seaside` have one list: they differ by the line the
scene tasks read.

**The three media kinds** across those rows:

| kind | in the base of | added by | removed by |
|---|---|---|---|
| `watching_tv` | `modern`, `cyber`, `nature` | `space`, `deep_space`, `mecha_war`, `atompunk` | `industrial_revolution`, `wartime_spy`, `upheaval`, `rebuilding`, `great_depression`, `wild_west`, `frozen`, `drowned_world` |
| `listening_to_radio` | `modern`, `cyber`, `nature` | `space`, `deep_space`, `mecha_war`, `atompunk`, `wasteland` | `industrial_revolution`, `wild_west`, `drowned_world` |
| `reading_newspaper` | `modern`, `nature` | `steampunk`, `atompunk` | `frozen`, `drowned_world` |

`at_internet_cafe_together` is in the worlds that have `gaming`, and in no other. Television is in
those and in `atompunk`; `frozen` keeps the radio;
and `wartime_spy`, `upheaval`, `rebuilding` and `great_depression` have the radio and the paper
without television. A premise beside a place brings none of the three, and alone reads its class's
base, as with every bound kind ([several worlds](#several-worlds)).

The classes are how the lists are written, and only the nature class does anything more. A car can
be bought in every world of the `modern`, `scifi`, `cyber` and `nature` classes,
`industrial_revolution` and `wasteland` included, except `communist_utopia`, `drowned_world` and
`last_train`, and in no `fantasy` world.

A persona whose `prefer_events` lists a kind her world lacks keeps a value that does nothing.
`fighting_together`, `cycling_together`, `disco_together`, `hot_tub_together`, `house_viewing_together`,
`on_high_speed_rail_together`, `at_internet_cafe_together` and `car_buying_together` are never drawn: a together action whose
event does not fit her world is refused before the judge and costs nothing, so the user's
`fight_together`, `cycle_together`, `disco_together`, `hot_tub_together`, `view_house_together`,
`high_speed_rail_together`, `internet_cafe_together` or `buy_car_together` is accepted only by a persona whose world has its
event ([together actions](#showering-bathing-and-the-sauna-together)). In `unclothed` the user's
`ask_wear`, `strip`, `ask_strip` and a `gift` of clothing are refused the same way
([a world without clothes](#a-world-without-clothes)); so are, in `no_toilets`, the user's
`toilet_together`, in `no_firearms` and `atlantis` a `give` of a weapon, and in `no_underwear`,
`no_outerwear` and `leaf_clothes` an `ask_wear` of a style the world rules out
([world rules](#world-rules)).

Nothing else is written per world, but for what `unclothed` and `battle_maidens` do to her clothes
and to the `naturism` key, and for the [world rules](#world-rules) below. A kind's cue, label and
words are the same in every world (a
`digital` persona's train is 火车), and what a kind's absence means holds in every world: a
persona with no `business_trip` is never at work on one, one with no `taking_selfie` sends no
selfie of her own accord, and `on_a_cruise` needs a leisure trip. The world's name reaches the
scene tasks: the `[角色]` line that the
[scene director](model-config.md#taskspde_scene--the-scene-director-opt-in) and the scene
secretary share ends with it:

| `setting` | words |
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

A card whose `setting` is absent or any other word has no world in that line. A card of several
worlds names them all after one `世界：`, joined by ` + ` ([several worlds](#several-worlds)). The
line is all the scene tasks read of her world: a place written in her `backstory` reaches her reply
and the World system's directors, not the scene director.

#### A world without clothes

In `unclothed` no one has ever worn anything. Its list is the `modern` class's base without
`saw_clothes`, and `strip`, `streaking` and `changing_clothes`, which fit every other world, are not
drawn there either, so none of the four life events about clothes comes up.

**She wears nothing.** Every picture, a 1:1 turn's, a group speaker's and an event message's, reads
什么都没穿 as the engine's line, over every other source: the request's `outfit`, a group
director's `clothing`, an event under way and the wardrobe steward, which is never asked. Every reply prompt
that carries her outfit line reads `- 此刻的穿着：什么都没穿`, a group speaker's and a message she
sends on her own included. No other line the engine writes applies: no swimsuit or sauna ladder, no
towel, no coat, no half undress, no outfit kept into the water, and a `sex_together` with
`remain_clothing: true` has nothing to keep; the user's `fkk` changes nothing she wears. The
picture's audit row records 什么都没穿 with `clothing_source` `engine`, and her stored outfit is
left as it is, as for every line the engine writes.

**What the user cannot ask.** An `ask_wear`, of any style or none, `strip`, `ask_strip` and a
`gift` of `kind: clothing` are refused before the judge, with or without the
LLM judge, and cost nothing, as a together action her world lacks does. A `give` is not refused: no give item is clothing.

**Naturism.** The `naturism` key reads no action in this world: a naturism together action makes
no taste roll, and the judge decides. Her fears still apply: with `fear_heat` a
`hot_spring_naked_together` reads as `dislike` ([what she loves and dislikes](#what-she-loves-and-dislikes)). A together action and its naturism
counterpart both show her naked.

Her trait sentences (`decorum`, `underwear`, `fear_cold` and the rest), the card's `wardrobe` and
`[你的衣柜]` are left as they are.

#### The battle maidens' world

In `battle_maidens` the fighters do not mind being seen. Its list is the `fantasy` class's base:
`on_the_road`, `on_a_carriage`, `fighting_together`.

**Naturism.** Where the taste roll reads `naturism` (every naturism together action, and an
`ask_wear` of `towel`, `leaves`, `leaf`, `foam`, `naked_apron`, or `underwear` while the `underwear` key is
`neutral`), a `naturism` that is `neutral` or absent reads as `love`: she accepts two times in
three before the judge ([what she loves and dislikes](#what-she-loves-and-dislikes)). `love` and
`dislike` stay as they are. Every rule that refuses before the judge comes first, and her fears
lower the taste as in any world: with `fear_heat`, a `hot_spring_naked_together` reads as
`neutral`, and the judge decides.

**A fight or a spar tears her clothes.** On the turn that starts a `fighting_together` or a
`sparring_together`, her clothing line in the picture's `[此刻穿着]` and in the reply's outfit line is the line she
would otherwise wear followed by `，在战斗中被撕破了大半`, whoever dressed her, the wardrobe steward
included; with no line it reads `衣服在战斗中被撕破了大半`. 什么都没穿 and the coat line stay as
they are. The picture's audit `inputs.clothing` keeps the untorn line; her stored outfit is the torn
one ([the line is stored](#the-line-is-stored)), so she stays torn until she changes, and a line
already torn is not torn again. A hunt tears nothing.

#### World rules

Beyond its list and its line, a world may carry a rule: a prohibition, its own reading of a card
key, a line for the wardrobe steward, a weight, its own reading of an action's field, or a kind it
gives over any place; and the nature class has two effects. Every
other world is its list and its line: what a line says of its people (vanity, makeup, smoking, the
arts, philosophy) reaches the scene tasks through the line and moves no weight, roll or gate. No
world's premise removes her say: whatever its line says, the judge still decides, and a refusal of
hers costs what it costs anywhere.

**Prohibitions.** A prohibition says that something does not exist.

| world | what does not exist | what follows |
|---|---|---|
| `unclothed` | clothes | [a world without clothes](#a-world-without-clothes) |
| `no_toilets` | toilets | `using_toilet` is never drawn, and the user's `toilet_together` is refused before the judge at no cost, as an action is in a world without its kind |
| `undersea` | weather, and a sea to go and see | `raining`, `snowing`, `thundering` and `want_to_see_sea` are never drawn. Nothing else reads it: the swim wishes and every water action are as anywhere |
| `no_firearms` | firearms | a `give` of `gun` is refused before the judge at no cost |
| `atlantis` | weapons | `fighting_together` never fits, so the user's `fight_together` is refused before the judge at no cost, and so is a `give` of `knife` or `gun`. A spar and a hunt remain |
| `no_underwear`, `no_outerwear`, `leaf_clothes` | kinds of clothes | the clothing lines, below |

A give the world refuses is refused before the judge, with or without the LLM judge:
the response in effect is `refuse`, the
give leaves nothing, and no line drops. A `knife` is given freely in `no_firearms`, and every other
item in both worlds. `no_toilets` is the only world without toilets: `paleolithic`, `rainforest` and
`dawn_of_creation` keep theirs.

**A card key a world reads its own way.**

| world | key | reads |
|---|---|---|
| `outbreak` | `hygienic` | everyone is clean: absent reads as `true`. A card that writes `true` or `false` keeps what it writes |
| `boom_years` | `loves_money` | everyone loves money: reads as `true` unless the card writes `false` |
| `body_cult` | `naturism` | the body is shown: `neutral` or absent reads as `love` in the taste roll, exactly as in `battle_maidens`. Nothing else of `battle_maidens` carries over: a fight or a spar tears nothing |
| `drinkers` | `alcoholic` | everyone drinks: absent reads as `true`. A card that writes `true` or `false` keeps what it writes |
| `eros_first` | `sex_addict` | absent reads as `true`. A card that writes `true` or `false` keeps what it writes |
| `crime_city` | `risky` | everyone takes risks: `neutral` or absent reads as `love`. A card that writes `dislike` keeps it |
| `crime_city` | `loves_stealing` | everyone steals: reads as `true` unless the card writes `false` |
| `jianghu` | `loyal` | everyone stands by their friends: reads as `true` unless the card writes `false` |

Each holds wherever the key is read. In `outbreak` a card without `hygienic` weighs
`showering`, `bathing`, `want_hot_spring` and `want_sauna` 3 times. In `boom_years` a card without
`loves_money` has 你很爱钱。 in her reply prompt, takes a `tip` or a give of a valuable two times in
three before the judge, and turns down the user's `ask_treat_meal` and `ask_treat_milk_tea` two
times in three ([what she loves and dislikes](#what-she-loves-and-dislikes)). In `drinkers` a card
without `alcoholic` is a drinker: the key counts among her habits for the pace of `indulgence`, a
high `indulgence` reads 很想喝一杯, she draws `drinking`, and a give of `alcohol` or a
`drink_together` takes no habit roll ([persona settings](#persona-settings)). In `eros_first` a
card without `sex_addict` weighs `sudden_desire`, `strip`, `streaking` and `just_have_sex` 3 times,
can draw `having_sex` and `masturbating`, and with `tones.erotic` above 0 has the 1 in 8 chance of
the `erotic` tone on an everyday turn ([when she wants you](#when-she-wants-you)). In `crime_city` a
card that writes neither key has 你爱偷东西。 in her reply prompt, and the taste roll reads `risky` as
`love` wherever it reads `risky` (on a `sex_together` asked without protection that `love` is
folded with `is_virgin` as usual) and reads `love` on a `commit_crime_together`
([what she loves and dislikes](#what-she-loves-and-dislikes)); she weighs `police_encounter` 3
times and can be arrested ([the arrest](#the-arrest)). In `jianghu` a card without `loyal` has
你很讲义气。 in her reply prompt, and with a neutral `fighting` takes the user's `fight_together` two
times in three before the judge.

**A line for the wardrobe steward.** Three premises, every place of the nature class and the
`nature` premise give the
[wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) one line, in
the `[世界规则]` section of its payload. The three premises' lines are rules, and each also leaves
only some `ask_wear` styles ([asking her to change](#asking-her-to-change)):

| world | the steward's line | `ask_wear` styles that remain |
|---|---|---|
| `no_underwear` | 这个世界没有人穿内衣 | every style but `underwear` and `lingerie` |
| `no_outerwear` | 这个世界的人只穿内衣、泳装、浴袍、浴巾或性感睡衣，不穿外衣 | `underwear`, `lingerie`, `sexy_pajamas`, `swimsuit`, `bathrobe`, `towel` |
| `leaf_clothes` | 这个世界的衣服只有树叶做的 | `leaves`, `leaf` |
| a place of the nature class, and `nature` | 她生活在大自然里：穿着耐用、方便干活，跟着天气和时令走 | every style |

- **The refusal.** An `ask_wear` of a style that does not remain is refused before the judge,
  with or without the LLM judge, and costs nothing: no gate or roll of the style's group is
  reached. An ask with no style is never refused by a clothing rule. `custom` is refused under
  `no_outerwear` and `leaf_clothes` and allowed under `no_underwear`.
- **The `underwear` key in `no_underwear`.** The two asks the key reads, `underwear` and
  `lingerie`, are refused by the world before any roll, and the steward's `[穿衣倾向]` leaves the
  key's line out, as her reply prompt leaves out the key's sentence. Only `no_underwear` drops
  them: under `no_outerwear` and `leaf_clothes` both read the key as anywhere.
- **What a line does not touch.** `strip`, `ask_strip` and a `gift` of clothing are as in any
  world. A line does not rewrite an outfit stored earlier, nor the card's own `clothing` text.
  With the steward off no line dresses her, and the refusals still hold.
- **`unclothed`.** With it among her worlds the steward is not asked at all, and every `ask_wear`
  is refused ([a world without clothes](#a-world-without-clothes)).

**Weights.** A world may weigh a kind within its category, as a persona key does; the factor
multiplies with the others and lifts no gate.

| world | kind | weight |
|---|---|---|
| `always_raining` | `raining` | 3 times; `snowing` is never drawn, in any month ([rain and snow](#rain-and-snow)) |
| `artists` | `flash_of_inspiration`, `creating` | 3 times each ([an idea, and creating](#an-idea-and-creating)) |
| `no_contraception` | `pregnancy_scare` | 3 times ([false alarms](#false-alarms)) |

**`sex_together` in `no_contraception`.** With it among her worlds a `sex_together` is taken in as
one with protection, whatever `protection` the request carries: the send routes clear the field
before the action is stored. Every reader then meets a plain `sex_together`. The action marker says
nothing of protection, `risky` and `is_virgin` are not rolled, what goodwill and the bond add to an
ask without protection does not apply, an accepted one adds no `play` on its turn, the history
routes return no `protection`, and the [button habits](insights.md#button-habits) do not count it as
without protection. The judge decides as on every `sex_together`
([the passion group](#the-passion-group)). An action stored before the card gained the premise stays
as it is. The premise rules no event, action or item in or out.

**A fight over any place.** `uncanny_powers`, `crime_city` and `jianghu` have `fighting_together`. It is the
one world-bound kind a premise gives over a place: with any of them among her worlds she has it, whatever
the places among them have, so the user's `fight_together` is not refused for her world. `atlantis`
among them still takes it away ([several worlds](#several-worlds)).

**The nature class.** With a place of the nature class (`steppe`, `seaside`, `remote_island`,
`wild_west`, `drowned_world` or `frozen`) or the `nature` premise as her world:

- **Dress.** The steward reads the class's line in `[世界规则]` (the table above). No `ask_wear`
  style is refused.
- **How she sees getting by.** Her reply prompt gains one trait sentence, the last of them:
  `你靠土地和时令过日子，看重实在的东西：收成、手艺、身边的人。`
  ([the trait sentences](eros-character/eros-character-v2.0.md#the-trait-sentences)). The voice
  prompt does not carry it, as it carries no trait sentence.

No other class has an effect of its own.

#### Several worlds

`setting` may be an array of worlds, as `["shang", "unclothed"]`. She then lives in all of them at
once: a place and its era, with the others laid over it.

**Reading the array.** The engine takes the array in the card's order, drops an unknown word, a
value that is not a string and a repeat, then keeps the first five places and the first eight
premises that remain, counted apart. A sixth place or a ninth premise is dropped where it stands,
and the members after it are still read: the longest array the engine reads whole has thirteen
members. The members kept stay in the card's order, places and premises interleaved as the card
wrote them. One left is that world, exactly as the string reads; none left reads as `modern`, as an
absent or unknown string does. The engine rejects no card for an array of another length.

**Places and premises.** A world is a place (an era, a land, a genre) or a premise: a statement
about how things are, which can be laid over any place. Twenty-seven
of the eighty-four are premises: `ancient`, `unclothed`, `technocracy`, `alien_arrival`, `uncanny_powers`, `artists`, `philosophers`, `economists`, `eternal_night`, `eternal_day`, `survival_crisis`, `crime_city`, `nature`, `police_state`, `penguin_rule`, `time_currency`, `drinkers`, `eros_first`, `no_underwear`, `no_outerwear`, `leaf_clothes`, `no_firearms`, `always_raining`, `no_toilets`, `undersea`, `no_contraception` and `jianghu`; the other fifty-seven are places. Alone, a
premise is read as every world is, with the list the tables above give it: `modern`'s, without
`saw_clothes` for `unclothed`, with `fighting_together` for `uncanny_powers`, `crime_city` and `jianghu`;
`ancient`'s is the `fantasy` class's base and `watching_show`, and `nature`'s the `nature` class's
base. Among several worlds it brings its line and its rules, and no list but as the rows below say.

**How they combine.** The lists unite, a prohibition wins, and any member's rule holds. A
prohibition is a world rule that says something does not exist: clothes, toilets, weather,
firearms, weapons, or a kind of clothes ([world rules](#world-rules)).

| what | with several worlds |
|---|---|
| a world-bound kind | fits when any place among her worlds has it; a premise adds none but the fight of `uncanny_powers`, `crime_city` and `jianghu`, so `["shang", "ancient"]` has `shang`'s list and `["fantasy", "nature"]` has `fantasy`'s. With no place among them, the list is `ancient`'s when `ancient` is among them, else `nature`'s when `nature` is, else `modern`'s: the era decides before the livelihood, so `["ancient", "nature"]` has `ancient`'s list |
| the fight (`uncanny_powers`, `crime_city`, `jianghu`) | any of them among her worlds gives `fighting_together`, whatever the places among them have, unless `atlantis` is among them too |
| what a world lacks | is no prohibition: what a world removes from its class's base writes that world's own list only. `fantasy` has no plane and `communist_utopia` no shopping and no police, and with `modern` beside it each has what `modern` has |
| no clothes (`unclothed`) | holds for them all, wherever it stands in the array, with everything of [a world without clothes](#a-world-without-clothes): she wears 什么都没穿 on every path; `strip`, `streaking`, `changing_clothes` and `saw_clothes` are never drawn, whichever place has `saw_clothes`; the user's `ask_wear`, `strip`, `ask_strip` and a `gift` of clothing are refused before the judge at no cost; the `naturism` key reads no action |
| no toilets (`no_toilets`) | holds for them all: `using_toilet` is never drawn, and the user's `toilet_together` is refused before the judge at no cost |
| under the sea (`undersea`) | holds for them all: `raining`, `snowing`, `thundering` and `want_to_see_sea` are never drawn |
| no firearms (`no_firearms`) | holds for them all: a `give` of `gun` is refused before the judge at no cost |
| no weapons (`atlantis`) | holds for them all: `fighting_together` fits none of them, whichever place has it, `dream` included, so the user's `fight_together` is refused, and so is a `give` of `knife` or `gun`, each before the judge at no cost |
| a clothing rule (`no_underwear`, `no_outerwear`, `leaf_clothes`) | the `ask_wear` styles that remain are those every rule among them leaves: `no_underwear` with `no_outerwear` leaves `sexy_pajamas`, `swimsuit`, `bathrobe` and `towel`; `no_underwear` with `leaf_clothes` leaves `leaves` and `leaf`; `no_outerwear` with `leaf_clothes` leaves none. No clothes comes first: with `unclothed` among them every `ask_wear` is refused, with a style or without |
| the steward's `[世界规则]` | carries every member's line, joined with `；` in the card's order; a member without one adds nothing, and the nature class's line is there once, at its first member, however many of its members are among them |
| `hygienic` | an absent key reads as `true` with `outbreak` among them |
| `loves_money` | reads as `true` unless the card writes `false`, with `boom_years` among them |
| `alcoholic` | an absent key reads as `true` with `drinkers` among them |
| `sex_addict` | an absent key reads as `true` with `eros_first` among them |
| `risky`, `loves_stealing` | with `crime_city` among them, a `neutral` or absent `risky` reads as `love`, and `loves_stealing` reads as `true` unless the card writes `false` |
| `loyal` | reads as `true` unless the card writes `false`, with `jianghu` among them |
| `naturism` | a `neutral` or absent key reads as `love` in the taste roll with `battle_maidens` or `body_cult` among them. No clothes comes first: with `unclothed` among them too, no naturism roll is made |
| a fight or a spar | tears her clothes with `battle_maidens` among them ([the battle maidens' world](#the-battle-maidens-world)), and tears nothing with `unclothed` among them too |
| a weight | holds with its world among them: `raining` weighs 3 times and `snowing` is never drawn with `always_raining`; `flash_of_inspiration` and `creating` weigh 3 times with `artists`; `pregnancy_scare` weighs 3 times with `no_contraception` |
| `sex_together` | is taken in as one with protection with `no_contraception` among them ([world rules](#world-rules)) |
| the nature class's two effects | hold with one place of the nature class or the `nature` premise among them, wherever it stands, over any place: `["medieval", "nature"]` is a farming village of the Middle Ages, with `medieval`'s list, the sentence and the line |
| the `[角色]` line | names every member in the card's order after one `世界：`, joined by ` + `: `世界：酒池肉林的商朝 + 没有衣服存在的纪元` |
| the class | none: a class only writes the list of a single world |

The order of the array decides which members a cap drops, and matters besides to the `[角色]` line
and to the steward's `[世界规则]`, and to nothing else.

| `setting` | what she has |
|---|---|
| `["shang", "unclothed"]` | `shang`'s kinds (`on_the_road`, `on_a_carriage`, `fighting_together`, `watching_show`, `showering`) and none of `modern`'s: no plane, no selfie. No clothes, in either order |
| `["fantasy", "modern"]` | both lists: a plane and a road on foot, and both `fight_together` and `cycle_together` can be accepted |
| `["communist_utopia", "modern"]` | `modern`'s list, shopping and the police included |
| `["paleolithic", "dream"]` | every world-bound kind, since `dream` has them all |
| `["artists", "eternal_night"]` | `modern`'s list: no place is among them. The two creative kinds weigh 3 times |
| `["fantasy", "eternal_night"]` | `fantasy`'s list: the premise adds no bicycle |
| `["modern", "no_toilets"]` | `modern`'s list, and no toilets |
| `["paleolithic", "nature", "no_toilets"]` | `paleolithic`'s list, the nature sentence and line, and no toilets |
| `["ancient", "philosophers"]` | `ancient`'s list: no place is among them |
| `["modern", "crime_city"]` | `modern`'s list and `fighting_together`; a neutral `risky` reads as `love`, and an absent `loves_stealing` as `true` |
| `["ancient", "jianghu"]` | `ancient`'s list and `fighting_together`; an absent `loyal` reads as `true` |
| `["modern", "battle_maidens"]` | both lists; a neutral `naturism` reads as `love`, and a fight or a spar tears her clothes |
| `["ancient", "no_firearms", "always_raining"]` | `ancient`'s list; a `give` of `gun` is refused, `raining` weighs 3 times and it never snows |
| `["wartime_spy", "atlantis"]` | both lists but `fighting_together`: no fight, and no `knife` or `gun` as a give |
| `["seaside", "no_outerwear"]` | `seaside`'s list; the nature sentence in her reply prompt, both lines in `[世界规则]`, and only six `ask_wear` styles |
| `["atlantis", "undersea"]` | `atlantis`'s list: no fight, and no `knife` or `gun` as a give; no weather and no sea to go and see |

**Every reader.** Everything that reads her world reads all of them: the draw and its weights, the
refusal before the judge and its zero cost, how a `sex_together` is taken in, what she wears, the toilet gate, the weather gate, the key
readings, the fight, the naturism taste, the torn line, the steward's `[世界规则]`, the nature sentence and the
`[角色]` line, on a 1:1 turn, a group speaker's turn and a message she
sends on her own. Wherever these pages say "in `unclothed`", or name another world that way, a
card of several worlds reads "with `unclothed` among her worlds"; where they say her world lacks an
event, it reads "her worlds, combined as above, lack it".

### Going out and going home

Two told incidents put her `outing` need into her day:

| kind | label | category | weight | cooldown | lasts | cue |
|---|---|---|---|---|---|---|
| `want_to_go_out` | 想出门 | `mid` | 1 | 24 h | 1 to 3 h | `（你现在很想出门走走。）` |
| `want_to_go_home` | 想回家 | `mid` | 1 | 24 h | 1 to 3 h | `（你现在很想回家。）` |

She is not offline and keeps replying. There is no gate, and both are drawn inside every
background, hospital included, where the cue opens with the background as every incident's
does: `（你正在住院。你现在很想出门走走。）`. Both are [middle-ground](#the-middle-ground)
kinds: with no background under way, what comes after one takes the front and the wish stays
behind it, so a walk the user asks for then does not cut `want_to_go_out` off. Both join
`prefer_events`' vocabulary like any `mid` kind. A high `outing` weighs `want_to_go_out` 3 times and a low one `want_to_go_home`;
a high `indulgence` weighs `want_to_go_out` twice ([below](#1-needs-weight-the-kind-pick)).
When it starts, `want_to_go_out` raises `outing` and `want_to_go_home` lowers it
([events move her state](#2-events-move-her-state)).

### Next to `/open`

An event's message counts as a message for the `/open` birthday and holiday check, so neither
greeting follows it on the same local day. An opener that is being generated when an event
message lands yields and returns `null`; an event does not yield to an opener. A greeting
carries the `正在经历` and `刚才` lines and no needs line, and `/open` returns `null` while an
offline kind or a date is under way. A spoken [beat](#the-script-of-an-event) counts as a message
for that check too.

### Storage

- `engine.persona_events` holds one row per event: `instance_id` (cascades with the instance),
  `session_id` (where it was drawn and told; set to NULL if the session goes), `event_key`
  (unique within the session), `kind`, `started_at`, `ends_at` and `message_id` (the message
  that tells it, or on any together kind a user's action placed, the user's message that
  asked; NULL for an offline kind she does not announce and for a together kind her own ask
  placed, and set to NULL if the message goes). Category and
  background-ness derive from the kind and are not stored. A row whose kind the build does not
  know is skipped on read. Her periods after the first have no row
  ([her cycle](#her-cycle)); a partial index, `persona_events_cycle_idx`, finds an instance's
  newest `period` and `period_scare` rows however old they are.
- The message is a row of `engine.chat_messages` with `metadata.proactive = 'event'`; the
  event's kind and times live in `persona_events`.
- `engine.persona_event_scripts` holds at most one row per event, keyed by `event_id`: `premise` and
  `beats` when the writer succeeded, neither when it failed. `engine.persona_event_beats` holds one
  row per spoken beat, with the message that spoke it; how far an event has got is the number of
  those rows. A beat whose message was deleted stays spoken. Both go with the event.
- Her state lives on the user row of each turn that stored it, as `metadata.needs`: a snapshot
  with `v: 2`, the ten values (`base`) and the ten moods under them (`mood`), the recent labels
  with their times (`labels`), what `fear_*` labels have added in the current run (`fear_run`),
  whether the turn ended with her speaking (`replied`), how often the reply has said each need
  (`voiced`) and when a message last woke her (`woke_at`). Levels are not stored. A partial index
  (`chat_messages_needs_idx`) keeps the newest-state read an index probe per session. A read
  passes over a snapshot whose `v` it does not know and uses the newest one it understands. A
  value without `v`, holding the four needs as levels, reads as a state with each need in the
  middle of its band (0.25, 0.50, 0.75) and everything else at rest.
- Stored `taking_space` and `fell_out` rows are rows of `persona_events` like any other, with
  `message_id` NULL; the choice that wrote them lives in `engine.life_choices`
  ([below](#where-the-choice-is-stored)).

### Beyond the chat

With [World Stories](world-system.md#world-stories) enabled, the story director reads the
instance's events directly, each with its label, a relative time and the message she told it
in, plus the background under way, the pair's relationship status and cold war, and its
`confess`, `partner_up`, `propose` and `break_up` choices (and stored `ask_for_space` ones) with
their outcome. It takes them as settled fact. A date, every naturism kind (a bath or a shower
together, `free_diving_together`, `naked_horse_riding_together`,
`naked_yoga_together`, `naked_hiking_together`, `naked_hot_spring_together`,
`naked_dancing_together`, `naked_massaging_together`, `naked_catching_fish_together`), every passion kind (`having_sex_together`, `body_washing_together`, `hot_tub_together`), `using_toilet_together`, `asleep_together` and `custom_together` are left
out: like the outcome of her sleep, bath and trip asks, they live in the conversation only. The messages she sends on her own are not part of its chat evidence, so
an event is never read as her answer to an unrelated line. The World Memories director reads a
background under way for every persona in the roster, stories or not, so a persona in hospital
is not scripted into a party. Both read event rows only: they hear of her first period, as of
any event, and of none [her cycle](#her-cycle) derives, and a `period` row is never the
background under way they read. Neither director writes events or changes the persona settings
above. Needs reach neither. Both are also given the world her card names, as the `world` field of
their payloads ([World system](world-system.md#worldview)).

## How the two interact

The needs factors below are second-stage factors; the others ([follow-on
factors](#follow-on-factors), `prefer_events`, `is_virgin`, `homesick`, `sex_addict`, `hygienic`, `employed`, `outdoorsy`, `moody`, `reading`, `narcissistic`, `fear_heat`, `sea_activities`, `water`, `tv`, `radio`, `loves_stealing`, `sentimental`) read no need.

### 1. Needs weight the kind pick

A needs factor scales a kind's weight within its category, in the second stage of the draw. It
steers which kind comes up, never whether a category does. The factors, from
`needs_factor` and `indulgence_factor` in `crates/eros-engine-core/src/events.rs`:

| need level | kinds | factor |
|---|---|---|
| `emotional` is `high` | `ex_message` | ×3 |
| `emotional` is `high` | `animal_encounter`, `want_quarrel`, `want_quarrel_stranger`, `want_quarrel_superior`, `want_quarrel_client` | ×2 |
| `outing` is `high` | `want_to_go_out` | ×3 |
| `outing` is `high` | `want_to_see_sea` | ×2 |
| `outing` is `low` | `want_to_go_home` | ×3 |
| `indulgence` is `high` | `want_to_go_out` | ×2 |
| `indulgence` is `high` | `drinking`, `smoking`, `smoking_weed` | ×3 |

The `indulgence` rows are a factor of their own and multiply with the rows above: `outing` and
`indulgence` both `high` weigh `want_to_go_out` ×6. `social` and the six feelings weight nothing. The factors apply only when the
deployment runs the judge and the persona has a stored state, folded to the moment of the call;
otherwise every factor is 1. A factor is not a gate: a kind weighted ×3 still has to be
eligible.

### 2. Events move her state

An event moves her state once, when it starts, by its kind. Nothing is written for it: a read
folds in every event of the instance that started after the stored state, each at its
`started_at` ([Time between turns](#time-between-turns)). The deltas are nominal
([Who moves it](#who-moves-it)), from `event_deltas` in `crates/eros-engine-core/src/needs.rs`:

| kinds | deltas |
|---|---|
| `want_quarrel`, `want_quarrel_stranger`, `want_quarrel_superior`, `want_quarrel_client`, `scolded_by_stranger`, `scolded_by_superior`, `scolded_by_client` | `irritability` +0.20, `dejection` +0.10 |
| `got_hit_by_stranger`, `got_hit_by_superior`, `got_hit_by_client` | `irritability` +0.20, `dejection` +0.10, `fear` +0.15 |
| `ex_message`, `ex_wants_back` | `anxiety` +0.12, `emotional` +0.15 |
| `unwell`, `sick`, `hospitalized`, `post_surgery` | `dejection` +0.12, `emotional` +0.15 |
| `period_scare`, `pregnancy_scare` | `fear` +0.25, `anxiety` +0.20 |
| `got_lost`, `missed_ride` | `anxiety` +0.10, `irritability` +0.10 |
| `want_to_quit_job`, `pondering_life` | `dejection` +0.10 |
| `want_to_go_out` | `outing` +0.25 |
| `want_to_go_home` | `outing` −0.25 |
| `bros_gathering`, `sis_gathering` | `social` −0.20, `elation` +0.10 |
| `flash_of_inspiration` | `elation` +0.20 |
| `on_a_date`, `traveling_together` | `outing` −0.25, `social` −0.15, `emotional` −0.10, `elation` +0.20 |
| `having_sex_together` | `emotional` −0.15, `anxiety` −0.10, `elation` +0.20; and `play` +0.20 when her ask [without protection](#her-ask-without-protection) or [out of temper](#out-of-temper) placed it |
| `asleep_together` | `emotional` −0.15, `anxiety` −0.10 |
| a together kind of the outdoor group ([together-action groups](#together-action-groups)), `barbecuing_together` included | `outing` −0.25, `social` −0.10, `elation` +0.10 |
| a together kind that stands for a give of an item: `smoking_together`, `smoking_weed_together`, `drinking_together`, `eating_hotpot_together`, `eating_together`, `cooking_together`, `eating_seafood_together`, `formal_dinner_together`, `drinking_milk_tea_together` | the give's row ([Gives move needs](#gives-move-needs)), and `social` −0.10 |
| any other together kind | `social` −0.10 |
| any other kind | none |

A kind takes the first row it matches, reading down. A together kind moves her state whoever
asked: the user's accepted together action, an accepted date and the user's yes to her own ask
all place the same rows. The extra `play` of the `having_sex_together` row is read from the ask that
placed the event; for the user's own `sex_together` without protection it comes from the action
([gives move needs](#gives-move-needs)).

The judge still reads the `[近期事件]` line, and a give's `[用户动作]` and later `[身体状态]`
lines, for everything it decides; it rates none of this.

### 3. An offline stretch stores no state

A turn silenced by an offline kind runs no judge, so it stores nothing and its message is no
input: no label, no contact, and no end to a wait for an answer. Through the stretch the fold
goes on from the last stored state, and the first turn that stores a state afterwards reads the result:
after a long stretch she reads lonelier than before.

Put together, the two form a loop: a persona who wants to go out
is likelier to draw `want_to_go_out`; the event raises `outing` when it starts; going out with
the user, on a date or in an outdoor together action, brings it down.

## Life choices

A *life choice* is a real request she puts to the user, with a real cost on some answers. It is
built from the machinery above: her ask is a proactive message, an accepted ask can place an
event, and the user answers through one endpoint. There are thirteen kinds:

| kind | she asks the user | rules |
|---|---|---|
| `confess` | to be together | [the romantic choices](#the-romantic-choices) |
| `partner_up` | to become partners | [the romantic choices](#the-romantic-choices) |
| `propose` | to marry her | [the romantic choices](#the-romantic-choices) |
| `break_up` | to break up | [the romantic choices](#the-romantic-choices) |
| `sleep_together` | to sleep with her | [the romantic choices](#the-romantic-choices) |
| `fall_asleep_together` | to fall asleep side by side, and no more | [the romantic choices](#the-romantic-choices) |
| `travel_together` | to go away together | [going away together](#going-away-together) |
| `bathe_together` | to take a bath together | [a bath together](#a-bath-together) |
| `body_wash_together` | during a shower her `bathe_together` started, to wash each other with their own bodies | [her offer to step the bath up](#her-offer-to-step-the-bath-up) |
| `hot_tub_together` | during a bath her `bathe_together` started, to soak in a hot tub together | [her offer to step the bath up](#her-offer-to-step-the-bath-up) |
| `formal_dinner` | to a formal dinner | [a meal or a formal dinner](#a-meal-or-a-formal-dinner) |
| `eat_together` | to eat a meal together | [a meal or a formal dinner](#a-meal-or-a-formal-dinner) |
| `bail_out` | to bail her out | [the arrest](#the-arrest) |

The first four are the only things that move the pair's
[relationship status](affinity-model.md#relationship-status). Over any status the pair can fall
into a [cold war](#the-cold-war), which no one asks for.

### When she asks

The engine checks at the end of every 1:1 text turn whose affinity evaluation committed (a
*judged turn*: the affinity evaluator ran and its verdict landed, whether or not the deployment
runs the PDE judge), after the commit and after the [label](#the-label-on-the-users-message) on it is
written, so her asks read the state the turn left her in. An ask comes later by however long the
label takes. The engine first starts or ends a [cold war](#the-cold-war), then
checks the kinds in this order: `bail_out`, `break_up`, her ask for sex
[out of temper](#out-of-temper), `confess`, `partner_up`, then `propose` or her sleep
ask, then `bathe_together`, then her offer to step that bath up (`body_wash_together` or
`hot_tub_together`), then `formal_dinner`, then `travel_together`, then `eat_together`. Each kind has a trigger of its own, read from
the committed, time-decayed state, and every kind also needs the
following, the streak with the exceptions it names:

- **A fresh streak.** Only judged turns after the session's *streak anchor* count. The anchor is
  the latest of its newest choice's `asked_at` and `resolved_at` (for a stored accepted
  `ask_for_space`, the end of its separation) and its newest `relationship` event, which every
  change of status or cold war writes. A judged action turn that fell while she waited for an
  answer that came belongs to that episode and counts for nothing; a lapsed ask anchors at
  `asked_at`, so action turns during its wait do count. The turn that converts an ignored ask is
  the first of the new streak. Asking consumes the streak: the next ask needs fresh judged turns.
  Four kinds count no judged turns: `bail_out`, whose trigger is a police event
  ([the arrest](#the-arrest)), `bathe_together`, whose trigger is sex together
  ([a bath together](#a-bath-together)), and `body_wash_together` and `hot_tub_together`, whose
  trigger is the shower or the bath under way ([her offer to step the bath
  up](#her-offer-to-step-the-bath-up)). Nor does a `sleep_together` asked
  [out of temper](#out-of-temper).
- **A clear runway.** No session of the persona has a pending choice, and the persona has no
  [date](activities.md), no stored separation (`taking_space`) and no `taken_away` under way. She has one life, so at most one ask is pending at a time: once
  one kind has asked, the later checks of the same turn find the runway closed. A date's own turns
  are never judged turns, so they never trigger one.
- **The right session.** A 1:1 text session of a genome persona. A voice session never triggers,
  delivers or resolves a choice, and a group session writes no affinity at all. A BYOC session
  never triggers one, because the resolution endpoint refuses BYOC.

The triggers are engine math over committed state; no judge is asked whether she should ask.

**Her work.** While a background is under way and a `temp_work` is in front, the seven asks
whose acceptance places an event with the user wait ([the middle ground](#the-middle-ground)):
`sleep_together`, `fall_asleep_together`, `bathe_together`, `body_wash_together`,
`hot_tub_together`, `eat_together` and `formal_dinner`. Nothing is recorded as settled and no
cooldown starts; the other six kinds are checked as usual.

**What she wants.** Six kinds also wait for her state ([needs](#needs)): she asks for the thing
when she wants it. Each condition is checked after the kind's other conditions and before the
runway:

| kind | she wants it when |
|---|---|
| `eat_together` | `social` reads `high`, or the card sets `gluttony` or `cooking` to `true` and `indulgence` reads `high` |
| `formal_dinner` | `elation` reads `high` |
| `travel_together` | `outing` reads `high` |
| `sleep_together` but [out of temper](#out-of-temper), `fall_asleep_together` | `play` or `elation` reads `high` |
| `bathe_together` | `elation` reads `mid` or `high`, and none of `anxiety`, `dejection`, `irritability`, `fear` reads `mid` or `high` |

The first five are not asked while `anxiety`, `dejection`, `irritability` or `fear` reads `high`.
`bail_out`, `break_up`, `confess`, `partner_up`, `propose`, `body_wash_together` and
`hot_tub_together` read no state.

- **Which state.** Every level but `social` is read from the state the turn left: the newest stored
  state at or before the turn's own user row, folded to the moment of the check, so what the turn
  did counts (a give of food she accepted on it has already eased `indulgence`). `social` is read
  as the first message of the run found her: the newest stored state strictly before the first
  message of the run the turn's message belongs to (the user's messages to her, in any session of
  hers, each less than 30 minutes after the one before, looked for over the 12 hours before it),
  folded to that message's `sent_at`. A message is itself the company that brings `social` down,
  so the state the turn left has already lost the want it answered.
- **When it is read.** Once per check, when the first trigger that has passed its other conditions
  asks for it, and kept for the later triggers of the same check. A check in which no trigger gets
  that far reads nothing.
- **Without the PDE judge** there is no state: every condition on her state counts as met. Her
  clock, her bedtime and the bath's conditions on sex together apply all the same, so such a
  deployment keeps all six kinds.
- **With the PDE judge and no state** (no stored state at or before the turn's row, none before the
  run's first message, or a read that failed): no condition on her state is met, and none of the
  six kinds is asked on that turn. So in a persona's very first run of messages none of them is.

On a woken turn ([Sleep](#sleep)) a cold war still starts or ends as on any other turn, and the
one ask checked is hers for sex [out of temper](#out-of-temper).

### Her ask and its delivery

When a trigger fires, in order:

1. **Her words.** The companion chat model generates the request through the same proactive
   path as an event message (persona, history window, memory recall, `[now]`; no judge, no
   streaming, no user row), under the scopes the pair's replies recorded, the ones her ordinary
   replies read; a pair with none recorded reads as romance-compatible. The stage cue is the final `user`
   turn and is never persisted; the cue of every kind is in
   [model-config.md](model-config.md#taskspde_decision--opt-in-llm-pde-judge). The message is an
   ordinary assistant row, `assistant_action_type = 'proactive'`,
   `metadata.proactive = 'life_choice'`, unread until the read call, with no post-process.
2. **The choice row.** One row in `engine.life_choices`, written in the same transaction as her
   message: the kind, status `pending`, and `asked_at`, which is the message's `sent_at`. The
   pending window is 24 hours; the expiry is `asked_at` plus 24 hours, derived and never stored.
   The write yields to a choice already pending in the persona, and to a streak anchor that moved
   since the trigger read it.

A blank or stripped-empty generation, or a failed one, writes nothing: no message, no choice
row, and a later qualifying turn may ask again. The check runs in the turn's post-process after the
affinity commit, the feeling clause and the label, so its generation delays none of them, and the
turn's own affinity write (state and event row, one transaction) is untouched. The pair's
recorded scopes decide eligibility and nothing else; her replies at resolution use the
resolution request's own scopes.

While a choice is pending and unexpired, the events route draws nothing for the persona. An
incident or a cooldown that was already running when she asked keeps running until the answer; an accept
that places an event, an accepted `confess`, `partner_up`, `propose` or `bail_out`, and a declined
`bail_out`, which places `taken_away`, cap it, but for a
[middle-ground](#the-middle-ground) event, which follows its own rules.

**Delivery.** The notification rides the per-turn affinity delta fetch,
[`GET /bff/v1/comp/affinity/{session_id}/event`](api-reference.md#get-bffv1compaffinitysession_idevent).
Its `event` object gains one optional field, `life_choice` (`id`, `kind`, `options`,
`asked_at`, `expires_at`, `message_id`), composed at serve time from the session's pending,
unexpired choice and absent otherwise. The ask lands seconds after the triggering turn's event
commits, so the fetch the turn itself releases usually misses it: an adapted client re-fetches
the delta when a history row carries `occasion: "life_choice"`. Both history routes
([canonical](api-reference.md#get-compchatsession_idhistorylimit20offset0) and
[BFF](api-reference.md#get-bffv1compchatsession_idhistorylimit50offset0)) expose a proactive
assistant row's `metadata.proactive` as an optional `occasion`, omitted on every other row. Her
ask row also carries a `life_choice` receipt (`id`, `kind`, `status`, `resolved_at`) on both
history routes and in the BFF start bundle, so a reload shows how the choice ended. Neither the
tier drop nor the status move of an answer is served on this route, so a client never meets an
unknown `event_type`; the new state comes back in the resolution response, and any other device
reads it from the absolute affinity route.

**Degradation is the design.** A downstream that has not adapted ignores the unknown field and
renders the ask as an ordinary proactive message, and its user replies in words. That is the
ignore path below. Nothing breaks; the choice UI is strictly additive.

### The user's answer

The answer is `POST /v2/comp/session/{session_id}/life-choices/{choice_id}` with
`{"response": "accept" | "decline"}`
([API reference](api-reference.md#post-v2compsessionsession_idlife-choiceschoice_id)),
or the user's own words, or silence:

| path | how it happens | choice status | cost |
|---|---|---|---|
| accept | the endpoint, `accept` | `accepted` | none, but for `break_up`, which lands chemistry in tier −1; what it starts or moves depends on the kind |
| decline | the endpoint, `decline` | `declined` | a tier drop for some kinds, none for a `sleep_together` asked [out of temper](#out-of-temper); a declined `bail_out` costs none and places `taken_away` |
| ignore | the first ordinary user message while it is pending | `ignored` | none, and no event |
| lapse | 24 hours with no answer and no message | stays `pending`, reads as expired | none |

**Accept and decline.** One transaction answers the choice and pays for it: the event an accept
places, or a `bail_out` decline, the status it moves, the line a decline drops and what an accepted break-up costs. What each kind does is in its section.
She then answers in one proactive message, `metadata.proactive = 'life_choice'`, generated with
the request's scopes and returned; a failed or empty reply leaves the answer and everything it
did in place. The tier drop's affinity event and its context keys are in
[affinity-model.md](affinity-model.md#life-choice-drops-and-the-cold-war-halving).

**A status that moved.** An action turn leaves her pending ask open, so the status can move
while the ask waits: her `propose` is pending and the user's own `break_up` is accepted. An
answer to `confess`, `partner_up`, `propose` or `break_up` that arrives when the status is no
longer one the kind is asked from is refused with `409` and writes nothing; the ask lapses on its
own. Only the status is read: a `break_up` asked in a cold war that has since ended can still be
answered.

**Ignore.** The first ordinary user text message that arrives while the choice is pending
resolves it: the status becomes `ignored`, at no cost and with no event, whatever the kind. No
tier changes; the judge reads the user's words like any other turn's and rates the turn itself.
The clock is the user row's `sent_at`: only a message sent after her ask converts it (one already
in flight when the ask landed answers nothing), and a queued or re-driven turn reads the same. An
**action turn** (a give, a tip, a kiss) does not resolve the choice: it is answered by its own
rules and the ask stays pending, as a gift while she waits is an attempt to mend, not an answer.
`/open` greetings and reactions resolve nothing.

**Lapse.** With no answer and no message for 24 hours the choice simply lapses. Its status stays
`pending` in the table and reads as expired everywhere: the delta field stops being attached,
the endpoint answers `409`, and a later message converts nothing. There is no cost; a later ask
needs its full trigger again.

A resolution and an incoming user message race transactionally. The first writer wins and the
loser writes nothing (the endpoint answers `409`).

The endpoint can answer as a server-sent event stream: a `resolved` frame with the committed
answer and the new affinity first, then her reply as it is generated. See
[the API reference](api-reference.md#streaming-open-events-and-life-choices).

### The cold war

When the user wears her patience out, the pair falls into a **cold war**. It is a flag on the
session's affinity row, over whatever status the pair has; ending it uncovers the status
underneath unchanged ([affinity-model.md](affinity-model.md#the-cold-war)). No one asks for it.

**When it starts.** After every judged 1:1 text turn, before her asks are checked, the engine
reads the judge's patience levels (`patience_grade`, 1 to 3, from each judged turn's
`state_after`) of the judged turns after the streak anchor, newest first. A cold war starts when
the newest three are all at the lowest level, 1, or when at least five of the newest seven are.
It also starts when a break-up is refused, hers or the user's, unless one is already on. No tier
gap, compatibility or status is read.

The levels are the judge's own, not the derived `patience`: the derived value is the level
boosted by the bond line, so with a low bond even the top level stays under 0.5, and a threshold
on it could hold a new relationship in a cold war for good. A turn whose `state_after` lacks the
level reads as the middle level, 2.

**When it ends.** When the newest three judged turns after the anchor are all above the lowest
level (four for a persona whose `avoidant` is `true`, two for one whose `avoidant` is `false`;
[her attachment](#her-attachment)), or when a break-up is accepted. Each start and each end writes a `relationship` event,
which moves the streak anchor: the turns that started a cold war do not count toward ending it,
and its end starts a fresh streak for every ask.

**What she says.** When a streak starts it, she says so in one proactive message through the same
path as an ask, under the engine's default scopes and with no choice row:
`metadata.proactive = 'cold_war'` (the history routes'
`occasion`), on the cue

```
（你对对方的耐心被磨光了。你决定不再给对方好脸色，告诉对方你现在不想好好说话。）
```

The flag is committed first: a failed or blank message leaves the cold war on, and she says
nothing. A cold war started by a refused break-up has no message of its own, her refusal being
that turn's reply, and ending one writes no message.

**While it lasts.**

- She keeps replying, coldly: the reply's `[relationship]` block ends with `你们正在冷战`, and
  the judge reads `冷战中=是`.
- Every positive committed delta on the four line axes is halved: at a close, on a refused
  action's verdict and on a date's settlement ([affinity-model.md](affinity-model.md#life-choice-drops-and-the-cold-war-halving)).
  Nothing drops when it starts.
- She asks for nothing warm: no `confess`, `partner_up`, `propose`, warm `sleep_together`,
  `fall_asleep_together`, `bathe_together`, `body_wash_together`, `hot_tub_together`,
  `travel_together`, `formal_dinner` or `eat_together`.
- From a breakable status she can ask to break up ([below](#the-romantic-choices)).
- She can ask for sex [out of temper](#out-of-temper), but not on the turn that starts the cold war.

A pending choice or a date under way holds a cold war back neither from starting nor from ending.
Only a 1:1 text session of a genome persona has one; a BYOC session stays at `none` with no cold
war.

### The romantic choices

Six kinds follow the relationship itself. Four move its status: `confess`, where she confesses
and asks to be together; `partner_up`, where she offers to become partners; `propose`; and
`break_up`. The other two are her ask to spend the night: `sleep_together`, for sex, or
`fall_asleep_together`, to fall asleep side by side and no more. The pair's status decides which
of the two she asks. `sleep_together` has two more forms, each with a section of its own: asked
[without protection](#her-ask-without-protection), under every rule here and more, and asked
[out of temper](#out-of-temper), which reads no status and shares none of the rules of this section
but the pair's compatibility, her period, and the water and the bed.

**Who qualifies.** `confess`, `propose`, `sleep_together` and `fall_asleep_together` are asked
only of a pair the caller has marked romantically compatible through the `affinity_scope` it
sends (the criterion is in the [API
reference](api-reference.md#post-v2compsessionsession_idlife-choiceschoice_id)). A pair that does
not meet it, or has no recorded scopes, is never asked them. `partner_up` and `break_up` do not
read the scopes: an incompatible pair whose chemistry leads is asked nothing, and once bond
overtakes, she offers a partnership. A status already reached is not undone when the scopes
change. The engine takes no gender or orientation and decides nothing about who is attracted to
whom.

**The status they are asked from.**

| kind | asked from |
|---|---|
| `confess` | `none`, `ex`, `partner`, `peer` |
| `partner_up` | `none`, `ex`, `peer` |
| `propose` | `dating`, `fwb`, `situationship` |
| `break_up` | a breakable status (`dating`, `partner`, `fwb`, `situationship`, `engaged`) while a cold war is on |
| `sleep_together` | `dating`, `engaged`, `fwb`, `situationship`, and `partner` at chemistry tier 4 or more |
| `fall_asleep_together` | `none`, `peer`, `ex`, and `partner` at chemistry tier 3 |

So `dating`, `engaged`, `fwb` and `situationship` are never offered a partnership, even when bond
later overtakes chemistry, and `engaged` is asked neither to confess nor to marry.

**When she asks.** The checks run where every choice's do, over the same committed, time-decayed
state and the same clear runway and right session; none of the warm ones while a cold war is on.
The *leading* line is the one with the higher tier; on equal tiers, the higher score, and an exact
tie is bond's. A judged turn is *warm* when its derived `warmth` and `patience` are both above
0.7, read from the turn's `state_after`; 0.7 is a rule threshold the engine owns, not a judge
band.

| kind | tiers | judged turns | waits |
|---|---|---|---|
| `break_up` | none | the newest 3 all at the judge's lowest patience level | none beyond a fresh streak |
| `confess` | chemistry leads, at tier 3 or more | the newest 3 all with `warmth` above 0.7 (5 or 2 by [`avoidant`](#her-attachment)) | 14 days from the session's latest status change, and from `confess`'s last answer of any kind |
| `partner_up` | bond leads, at tier 3 or more | the newest 3 all with `patience` above 0.7 (5 or 2 by [`avoidant`](#her-attachment)) | 14 days from the session's latest status change, and from `partner_up`'s last answer of any kind |
| `propose` | chemistry and bond at tier 4 or more | at least 5 of the newest 8 warm (7 or 3 by [`avoidant`](#her-attachment)) | 14 days from an accepted or ignored `propose`; after a decline or a lapse, a fresh streak |
| `sleep_together`, `fall_asleep_together` | chemistry tier 3 or more; [without protection](#her-ask-without-protection), chemistry tier 4 (`partner`: 5) and bond tier 3 | the newest 3 all warm | never again once settled (below) |

`confess` reads warmth alone and `partner_up` patience alone: warmth is boosted by chemistry and
patience by bond, so with the other line under about 0.415 a warm turn cannot happen, and a
clearly one-sided pair would never be asked. A *status change* is a `relationship` event whose
status moved; a cold war starting or ending is not one. An answer of any kind is an accept, a
decline or an ignore; a lapse is not. The turn that starts a cold war moves the streak anchor, so
`break_up` needs three more turns at the lowest level after it. When `propose` and her sleep ask
both qualify on one turn, `propose` fires. While her period is under way
([her cycle](#her-cycle)) she does not ask `sleep_together` after a turn, nor `fall_asleep_together` in
its place; the ask waits for a turn after her period. Her ask out of temper can still come during it,
[in place of a sudden desire](#in-place-of-a-sudden-desire). `propose`, and `fall_asleep_together` where
the status calls for it, are asked as on any day. The same holds while the pair is in the water
or in bed, the cooldown of a kind in water ([together-action groups](#together-action-groups):
`swimming_together`, `scuba_diving_together`, `surfing_together`, `windsurfing_together`, `hot_spring_together`, `showering_together`,
`bathing_together`, `body_washing_together`, `hot_tub_together`, `free_diving_together`, `naked_hot_spring_together`) running or
`having_sex_together` under way: she does not ask `sleep_together`, and the ask waits for a
judged turn after it ends.

Either sleep ask also waits until she wants it, `play` or `elation` at `high`, and neither comes
while a negative feeling is at `high` ([what she wants](#when-she-asks)). `fall_asleep_together`
comes only within an hour of her bedtime on her card's clock: from an hour before the start of her
[sleep](#sleep) window, included, to an hour after it, excluded, so 00:00 to 02:00, or 03:00 to
05:00 for a `nightowl`. A card with no valid `timezone` is never asked it, and a pair whose status
calls for it then gets neither sleep ask. Neither is raised on a turn that woke her, nor on the
later turns of the run of messages it began ([sleep](#sleep)), so after her bedtime she asks only
in a chat that has kept her up. `propose` reads no state and no clock.

The four status kinds can be asked again whenever their status, wait and streak allow, so after a
break-up the pair can go round again, once chemistry has made the climb: an accepted break-up
lands it in tier −1, and her `confess` needs it leading at tier 3 or more. Her sleep ask is once
only. Each of its forms is *settled* in a session, and never fires there again, by an answer to one
of her asks or by an ask of the user's own that she accepted, in the session or in a date of it:

| her ask | settled by her asks the user accepted or ignored | settled by the user's own ask she accepted |
|---|---|---|
| `fall_asleep_together` | `fall_asleep_together` | `fall_asleep_together` |
| `sleep_together`, ordinary | `sleep_together`, ordinary or without protection | `sex_together`; on a card whose `is_virgin` is `true`, none |
| `sleep_together` without protection | `sleep_together` without protection | `sex_together` with `protection: false` |

So a pair whose ordinary ask is settled can still be asked without protection, once, when it is
close enough. An ask out of temper settles nothing and is settled by nothing: it has
[a wait of its own](#out-of-temper). A refused ask settles nothing, and her ask already pending stays
as it is, to be answered or to lapse. A pair once asked to fall asleep together can still be asked
for sex once its status qualifies.

**The user's `propose` and `break_up`.** Both carry no field and are not together actions: they
place no event and are not picture turns of their own. Before the judge, the user's `propose` is
refused unless the status is `dating`, `fwb` or `situationship`, and the user's `break_up` unless
the status is breakable; such a refusal has no effect, and the judge is not asked.
Otherwise the judge decides: an accepted `propose` makes the pair `engaged`; an accepted
`break_up` makes them `ex`, ends a cold war and lands chemistry in tier −1
([below](#what-a-break-up-costs)), and a refused one keeps the status and starts a
cold war if none is on. A refusal drops no line. A turn whose judge failed accepts, as for any
action, and the status moves. The status moves in the transaction that stores
the answer, on the turn's session, or on a date on the session the invitation was sent in. On a
BYOC instance no status moves: the user's `propose` goes to the judge from any status and moves
nothing, and `break_up` is always refused. The user may ask again; the judge decides each time.
While the deployment has [`tones.emotional`](model-config.md#tones--chat-tones-chat-task-only)
above 0, her reply to either is in the `emotional` tone, accepted or refused.

**Her ask.** It is delivered as every ask is ([above](#her-ask-and-its-delivery)), with no tier
gap. The stage cues are in
[model-config.md](model-config.md#taskspde_decision--opt-in-llm-pde-judge).

**The answer.** The same endpoint, the same `409` rules, a `409` too when the status has moved
([above](#the-users-answer)), and the same response shape.

| kind | accept | decline |
|---|---|---|
| `confess` | `none` or `ex` becomes `dating`, `partner` becomes `fwb`, `peer` becomes `situationship`; an incident under way ends | the status stays; chemistry drops one tier |
| `partner_up` | the pair becomes `partner`; an incident under way ends | the pair becomes `peer`; nothing drops |
| `propose` | the pair becomes `engaged`; an incident under way ends | the status stays; bond and chemistry each drop one tier |
| `break_up` | the pair becomes `ex`, the cold war ends, and chemistry lands in tier −1 ([below](#what-a-break-up-costs)) | the status stays and the cold war goes on, or starts if it had ended; nothing drops |
| `sleep_together` | a 30-minute `having_sex_together` starts now, returned as `event`, as the user's accepted `sex_together` does; an incident under way ends | chemistry drops one tier; nothing drops when it was asked [out of temper](#out-of-temper) |
| `fall_asleep_together` | an `asleep_together` of one to four hours starts now, returned as `event`, as the user's accepted `fall_asleep_together` does; she keeps replying, and an incident under way ends | chemistry drops one tier |

An accept costs nothing, `break_up`'s aside, and leaves a background running; only `sleep_together` and
`fall_asleep_together` return an `event`. "An incident under way ends" in the table leaves out a
[middle-ground](#the-middle-ground) event with room behind it, and an accepted `confess`,
`partner_up` or `propose` never ends a `temp_work`. An ignore and a lapse cost nothing, whatever the kind.
A status move is written with a `relationship` event in the same transaction
([affinity-model.md](affinity-model.md#relationship-status)). A decline's drop is the landing
rule of a refused action applied to the lines named, in the same transaction as the resolution,
and its pending deltas are cleared. An action turn resolves nothing.

The story director reads the four status kinds with their outcome, and the pair's status and
cold war, as engine-recorded facts ([beyond the chat](#beyond-the-chat)); the outcome of her
sleep ask lives in the conversation only.

#### Her ask without protection

For a pair one step closer, her `sleep_together` is without protection. It is the same ask, raised
by the same trigger, when all of these hold beside the ordinary ask's conditions:

- chemistry at tier 4 or more, 5 or more for a `partner`, and bond at tier 3 or more;
- the card's `risky`, as her worlds read it, is not `dislike`;
- on a card whose `is_virgin` is `true`, an ordinary `sleep_together` of hers has been accepted, in
  any session of the persona. An ask out of temper does not count, nor does the user's own
  `sex_together`;
- it is not settled in the session ([above](#the-romantic-choices)).

When they do not all hold, the trigger goes on to the ordinary ask.

**The user is not told.** The ask is made on the ordinary cue, so its words give no hint, and no
response, receipt or stream frame carries the difference: a client draws a `sleep_together` like any
other. The user finds out from her reply to a yes, whose cue says so:

| her worlds | the cue of her reply to a yes |
|---|---|
| any | `（对方答应了你的邀请，你们这次不戴套。）` |
| any, on [her ovulation day](#her-ovulation-day) | `（对方答应了你的邀请，你们这次不戴套，想来得粗暴、激烈一点。）` |
| [`no_contraception`](#world-rules) among them, on any day | `（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）` |

Where there is no contraception, protection means nothing, and the same ask under the same
conditions is for rough sex. The world and the day are read when the user answers.

**The answer** costs and places what the ordinary ask's does: a no drops chemistry one tier, on the
ordinary cue, and a yes starts the `having_sex_together`, which adds `play` +0.20 to what it does to
her state ([events move her state](#2-events-move-her-state)). The reply to a yes is one of the
moments of [the `erotic` tone](#when-she-wants-you).

#### Out of temper

When she is upset she may ask for sex to let it out: the same `sleep_together` on the wire, asked
from temper instead of warmth, always without protection. Only she can start it; no user action
asks for it. It comes after a turn, or [in place of a sudden desire](#in-place-of-a-sudden-desire).

The first kind is checked for after every judged 1:1 text turn, after `break_up` and before `confess`,
and needs all of:

- a cause (below), and its draw under the chance (below);
- a romantically compatible pair, read as for the other romantic choices;
- more than 50 messages between her and the user, over all her 1:1 text sessions with them. The
  user's lines answered as one turn count as one message, and so do the rows of one reply;
  product-help rows do not count;
- no such ask of hers in the last 3 days, in any session of the persona, whatever became of it;
- her period not under way, no cooldown of a kind in water running and no `having_sex_together`
  under way;
- no `temp_work` holding the front ([the middle ground](#the-middle-ground));
- the clear runway and the right session every ask needs ([when she asks](#when-she-asks)).

It reads no status, no tier but the chance's and the woken cause's, no warmth, no want and no card
key. A cold war does not hold it back, except on the turn that starts one: that turn she says only
that.

| cause | holds when | the draw is fixed by |
|---|---|---|
| a bad event | one of the kinds below started within the last 60 minutes; the newest counts | the event's id |
| bad feelings | at least three of `anxiety`, `dejection`, `irritability` and `fear` read `high` as the turn left her, and fewer than three did as its message found her | the user message's id |
| woken | this message is the one that woke her ([sleep](#sleep)), and chemistry is in tier −1 or −2 | the user message's id |

The kinds: `want_quarrel`, `want_quarrel_stranger`, `want_quarrel_superior`, `want_quarrel_client`,
`scolded_by_stranger`, `scolded_by_superior`, `scolded_by_client`, `hit_stranger`, `hit_superior`,
`hit_client`, `got_hit_by_stranger`, `got_hit_by_superior`, `got_hit_by_client`,
`ex_message`, `ex_wants_back`, `breakup` and `police_encounter`. A bad event in the hour is the cause
drawn, whatever else holds. Without her state (no PDE judge, or a failed read) the feelings are no
cause; the other two need none.

**The chance** is `min(1, 1/4 + 0.5 × max(goodwill, 0) + bond)`, the bond's part `0.1`, `0.2` or `0.3`
at bond tier 3, 4 or 5: a quarter, plus the share that goodwill and the bond take off
[a refusal's drop](affinity-model.md#refused-actions). A draw is fixed by its id, so the later turns
of the hour do not roll the same event again.

**What she says.** While the deployment has
[`tones.emotional`](model-config.md#tones--chat-tones-chat-task-only) above 0, her ask and her reply
to either answer are in the `emotional` tone, and never in the `erotic` one; with it off they are
ordinary messages. The ask says what it is:

| | cue |
|---|---|
| her ask | `（你心里憋着一股火，不想讲道理，只想和对方狠狠做一场，把火发泄出来。你直接开口，问对方来不来，希望对方给你一个答复。）` |
| her reply to a yes | `（对方答应了。你火气还没消，你们现在就上床，这次不戴套。）`; with `no_contraception` among her worlds, `（对方答应了。你火气还没消，你们现在就上床。）` |
| her reply to a yes, on [her ovulation day](#her-ovulation-day) | `（对方答应了。你火气还没消，你们现在就上床，这次不戴套，想来得粗暴、激烈一点。）`; with `no_contraception` among her worlds, `（对方答应了。你火气还没消，你们现在就上床，想来得粗暴、激烈一点。）` |
| her reply to a no | `（对方没有答应，你的火气还没消。）` |

**The answer.** A yes starts the 30-minute `having_sex_together`, as the ordinary ask's does, with the
`play` of an ask without protection, and ends no cold war. A no, an ignore and a lapse cost nothing.

##### In place of a sudden desire

When the [events route](api-reference.md#post-v2compsessionsession_idevents) draws `sudden_desire`
while her period is under way or on her ovulation day, her one message is this ask, if all four hold:

- the pair is romantically compatible by the scopes its replies last recorded, not the request's;
- there are more than 50 messages between her and the user, counted as above;
- no cooldown of a kind in water is running and no `having_sex_together` is under way;
- she has the clear runway and the right session every ask needs.

No cause is needed and no chance is rolled; her period and the three days since her last ask are not
read. When one of the four fails she tells `sudden_desire` as any event ([how she tells it](#how-she-tells-it)).

The `sudden_desire` event is written first, with its usual length and cooldown, no message of its own
and no [script](#the-script-of-an-event). The ask is then generated under the recorded scopes, on the
cue above, and is an ask like any other: its choice row, its answer and the three days it holds back
the next ask after a turn. When no ask comes of it (a blank reply, a failed call, another ask of hers
or a change of their status that landed first), the event stays and she says nothing.

#### What a break-up costs

An accepted break-up, her ask accepted by the user or the user's `break_up` accepted by the judge,
lands the chemistry line in tier −1 in the write that makes the pair `ex`: with a chemistry score
at `0` or above, both its axes are set to `−0.075`; a score already below `0` stays. Bond is not
touched. The `relationship` event carries the move, and no drop event of its own is written. An
intimate event under way ends when the chemistry tier fell
([above](#when-chemistry-falls-the-intimate-event-ends)); any other incident or cooldown and a
background go on. A refused break-up costs nothing, and on a BYOC instance, where no status moves, nothing
drops. The arithmetic and the event row are in
[affinity-model.md](affinity-model.md#what-a-break-up-costs).

Tier −1 reads as tier 1, so after a break-up every chemistry gate reads the bottom rung: her
`confess` waits for chemistry to lead at tier 3 or more again, and her sleep ask for its own
tier. While the pair is `ex`, her reply prompt names it from
[the ex relations](affinity-model.md#the-ex-relations) and carries one line on how she is with an
ex ([`[relationship]`](affinity-model.md#relationship)).

#### Her attachment

The card's `avoidant` key ([persona settings](#persona-settings)) moves three of her asks and the
end of a cold war, and nothing else:

| | avoidant (`true`) | secure (absent) | anxious (`false`) |
|---|---|---|---|
| `confess`, `partner_up`: the newest N judged turns all qualify | 5 | 3 | 2 |
| `propose`: N warm turns among the newest 8 | 7 | 5 | 3 |
| a cold war ends: the newest N judged turns all above the lowest patience level | 4 | 3 | 2 |

What makes a turn count, every tier bar, wait and gate are the same for all three. Her sleep ask shares the
proposal's window and keeps its own streak of three, an ask out of temper reads neither; `bathe_together`,
`body_wash_together`, `hot_tub_together`, `travel_together`,
`formal_dinner`, `eat_together` and `break_up` do not read the key, nor does the start of a cold
war. A BYOC session has no status ask and no cold war, so there the key is its sentence alone.

### Going away together

`travel_together`: she suggests that the two of them go away together. It is warm like the
romantic choices, but it does not read the pair's scopes, so a pair they never reach can be asked.

**When she asks.** The check runs after the romantic ones, the bath's and the formal dinner's, and
before the everyday meal's ([a meal or a formal dinner](#a-meal-or-a-formal-dinner)), after every
judged 1:1 text turn, over the same committed, time-decayed state and the same clear runway and
right session, and never while a cold war is on. It needs bond tier 3 or more and the 3 newest
judged turns warm, and no background may be under way; her period is no background
([her cycle](#her-cycle)), and a [middle-ground](#the-middle-ground) event that has stepped
back is one. It also waits until she wants out: `outing` reads `high`, and no
negative feeling does ([what she wants](#when-she-asks)). `want_to_go_out` raises `outing`
([events move her state](#2-events-move-her-state)), and the trip a yes places brings it down.
An accepted or ignored `travel_together`
holds the next ask back for 14 days from its answer; after a decline or a lapse she asks again
once the session has a fresh streak. When an earlier kind qualifies on the same turn it goes
first, and its pending ask closes the runway.

**Her ask.** It is delivered as every ask is: her words first, then the choice row beside them,
no tier gap, the same 24-hour window and the same `life_choice` field on the affinity delta.

**The answer.** The same endpoint, the same `409` rules and the same response shape.

| path | choice status | cost | what happens | her words |
|---|---|---|---|---|
| accept | `accepted` | none | a `traveling_together` event starts now, returned as `event` | a generated reply that knows how long the trip is |
| decline | `declined` | none | nothing | a generated, disappointed reply |
| ignore | `ignored` | none | nothing | none of its own: the turn runs as any other |
| lapse | stays `pending`, reads as expired | none | nothing | none |

**The trip.** `traveling_together` (和对方一起旅行) is a non-drawable background in the `trip`
category, lasting 48 to 72 hours, drawn uniformly in whole hours when the user accepts. Starting
it ends an incident under way; a [middle-ground](#the-middle-ground) event with room behind it
is not ended, and the trip brings it back to the front. She does not tell it as an event, since her reply to the yes
already does, and she keeps replying throughout: it is not offline. `正在经历` and the judge read
it like any background. While it lasts no second background and no kind that can take her offline
is drawn, `on_the_road`, `admiring_scenery` and `taking_selfie` follow it as they follow her
own trips, and [the vehicles](#on-the-move) come up with the cue that she is travelling with the
user. It is instance-scoped like every event.

**Other asks during the trip.** An accepted trip anchors the streak at the answer, so another
ask can come while they are away.

### A bath together

`bathe_together`: she asks the user to take a bath with her. Like the romantic choices, she asks
it only of a romantically compatible pair, and a reply typed in words settles it at no cost. No
answer costs anything: bathing together is an everyday activity with no sexual meaning, and
declining her ask declines a bath.

**When she asks.** Only after sex together. The check runs after the romantic ones and before the
formal dinner's, after every judged 1:1 text turn, over the same clear runway and right session,
and never while a cold war is on. It needs all of:

- a romantically compatible pair, read as for the romantic choices; a persona whose `hygienic` is
  `false` never asks;
- sex together in this session: the persona's newest `having_sex_together` was placed in this
  session, started at least 20 minutes before the check, and ended no more than 2 hours before
  it, by its `ends_at` as stored (so one that a fall in chemistry ended early counts from that
  moment). The user's accepted `sex_together` and the user's yes to her `sleep_together` both place
  it; her own `having_sex` and `just_have_sex` do not;
- she has not washed since: no `showering`, `bathing` or kind in water (`swimming_together`,
  `scuba_diving_together`, `surfing_together`, `windsurfing_together`, `hot_spring_together`,
  `showering_together`, `bathing_together`, `body_washing_together`, `hot_tub_together`,
  `free_diving_together`, `naked_hot_spring_together`) of the persona
  started at or after the sex event started;
- what is under way is that sex event or nothing: no other incident and no
  [cooldown](#the-cooldown-of-a-together-action);
- no `bathe_together` was asked in any session of the persona since the sex event started,
  whatever became of the ask;
- her period not under way ([her cycle](#her-cycle));
- she is in good spirits: `elation` reads `mid` or `high`, and none of `anxiety`, `dejection`,
  `irritability`, `fear` reads `mid` or `high` ([what she wants](#when-she-asks)). These are the
  levels at which her `[mood]` carries the `elation` line ([where the state shows
  up](#where-the-state-shows-up)).

No tier and no count of judged turns is read. The window is an outer bound: from rest, the sex
event's own `elation` +0.20 ([events move her state](#2-events-move-her-state)) keeps `elation`
at `mid` for about 49 minutes after the event started, so later in the window she asks only where
the chat has kept her glad. Without the PDE judge there is no state, and the condition on her spirits
counts as met.

Held back, the ask only waits: nothing is settled and no cooldown starts, so the next judged turn
that qualifies may ask.

An accepted or ignored `bathe_together` holds the next ask in the same session back for 7 days
from its answer; the once-per-sex rule above counts every session of the persona. After a decline
or a lapse no wait starts, and she can ask again after the next sex together.

`having_sex_together` in the foreground does not hold this ask back: it is what raises it. It
still holds `sleep_together` back ([the romantic choices](#the-romantic-choices)). While she
rides a vehicle, an accepted `sex_together` writes a `having_sex_together` of one second beside
the ride ([on the move](#on-the-move)); it counts as sex together, its window read from its own
`ends_at`. The ride is then her foreground, so she does not ask on it; once the ride is over she
can, while the window holds. The second beside a `temp_work` that holds the front counts the
same way, and she does not ask while her work still holds it
([the middle ground](#the-middle-ground)). A trip under way does not hold the bath back. She has one ask
pending at a time, so when a romantic kind qualifies on the same turn it goes first and its
pending ask closes the runway.

**Her ask.** It is delivered as every ask is: her words first, then the choice row beside
them, no tier gap, the same 24-hour window and the same `life_choice` field on the affinity
delta. Her ask is generated on the cue
`（你们最近越来越亲密，你很想和对方一起洗个澡。你决定主动开口，问对方愿不愿意和你一起洗，希望对方给你一个答复。）`;
her replies at resolution use the resolution request's own scopes.

**The answer.** The same endpoint, the same `409` rules and the same response shape.

| path | choice status | cost | what happens | her words |
|---|---|---|---|---|
| accept | `accepted` | none | a `showering_together` or `bathing_together` event starts now, one or the other at even odds, returned as `event` | a generated reply on `（对方答应了和你一起洗澡，你们现在一起站在花洒下。）` for a shower, `（对方答应了和你一起洗澡，你们现在一起泡在浴缸里。）` for a bath |
| decline | `declined` | none | nothing: an incident under way goes on, a `having_sex_together` included | a generated reply on `（对方没有答应和你一起洗澡，你有点失落。）` |
| ignore | `ignored` | none | nothing | none of its own: the turn runs as any other |
| lapse | stays `pending`, reads as expired | none | nothing | none |

**The bath.** The accept turns out a shower or a bath at even odds: `showering_together`
(和对方一起淋浴) or `bathing_together` (和对方一起洗澡), the two kinds the user's
`shower_together` and `bath_together` place. Either is
[a cooldown](#the-cooldown-of-a-together-action) of 30 minutes from the accept: no event is drawn
while it runs, and her reply to the yes reads it as starting. Starting it ends an incident and a
cooldown under way; a background under way goes on, and a
[middle-ground](#the-middle-ground) event with room behind it steps back. She does not tell it as an event, since her
reply to the yes already does, and she is with the user: it is not offline. It is instance-scoped
like every event.

**Her picture.** When the answer's request carries `image` and the deployment configures
`[tasks.chat_image_prompt_compose]`, her reply to an accepted `bathe_together` carries her
picture, as an event message does: composed from what she just said, with the shower or bath the
accept started as her state, after her words. The response carries `image_request`, and a stream
sends the `image_request` frame after `done`
([API reference](api-reference.md#post-v2compsessionsession_idlife-choiceschoice_id)). A
composition that fails sends her words without a picture, and the answer stands. The picture's
audit row in `engine.chat_images_events` has `source = 'event'`. A yes to her offer to step the bath
up carries her picture the same way ([below](#her-offer-to-step-the-bath-up)). A decline, and every
other kind's answer, carries no picture.

The bath stays out of her world story: the story director's events leave out every
`showering_together` and `bathing_together`, so, as with her sleep ask, its outcome lives in the
conversation only.

### Her offer to step the bath up

`body_wash_together` and `hot_tub_together`: during the shower or the bath the user's yes to her
`bathe_together` started, she asks once more, whether to step it up. In a shower she offers a body
wash, in a bath a hot tub. The two kinds have the names of the user's own actions
([together actions](#showering-bathing-and-the-sauna-together)), and a yes places the events those
place.

**When she asks.** The check runs right after the bath's, after every judged 1:1 text turn, over the
same clear runway and right session, and never while a cold war is on. It needs all of:

- the cooldown running is a `showering_together` or a `bathing_together` that the user's yes to her
  `bathe_together` placed in this session. A shower or a bath the user's own action placed offers
  nothing;
- a romantically compatible pair, read as for the romantic choices;
- her world has the kind she would offer: every world has the body wash, and the worlds that have a
  disco the hot tub ([her world](#her-world));
- the draw is under her [goodwill](affinity-model.md#goodwill) toward the user. There is one draw per
  bath, uniform in `[0, 1)` and fixed by the bath event's id, so every turn of that bath reads the
  same one. Her goodwill is therefore the chance that a bath's draw allows the offer: always at `1`, for half
  of her baths at `0.5`, never at `0` or below. The offer itself is made after a judged turn while
  the shower or the bath still runs, so a bath with no such turn has none;
- she has not made the offer since that bath started, in any session of the persona, whatever
  became of it.

It reads none of her state, no tier and no count of judged turns, and it has no cooldown of its own:
once per bath, and the 7 days of `bathe_together`, bound it. None is raised on a woken
turn.

**Her ask.** It is delivered as every ask is: her words first, then the choice row beside them, no
tier gap, the same 24-hour window and the same `life_choice` field on the affinity delta. Its cue is
`（你们正一起淋浴。你想更进一步，用自己的身体帮对方打上泡沫、慢慢搓洗。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）`
in a shower and
`（你们正一起泡澡。你想换到按摩浴缸里，和对方一起泡在水流里。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）`
in a bath.

**The answer.** The same endpoint, the same `409` rules and the same response shape.

| path | choice status | cost | what happens | her words |
|---|---|---|---|---|
| accept | `accepted` | none | a `body_washing_together` or `hot_tub_together` event starts now for 30 minutes and takes the place of the shower or the bath, returned as `event` | a generated reply on `（对方答应了，你现在用自己的身体帮对方打泡沫、搓洗。）` for a body wash, `（对方答应了，你们现在一起泡在按摩浴缸的水流里。）` for a hot tub |
| decline | `declined` | none | nothing: what is under way stays as it is | a generated reply on `（对方没有答应，你们继续一起淋浴。）` or `（对方没有答应，你们继续一起泡澡。）`; on `（对方没有答应。）` when that shower or bath is no longer what she is doing |
| ignore | `ignored` | none | nothing | none of its own: the turn runs as any other |
| lapse | stays `pending`, reads as expired | none | nothing | none |

An accept places the event whether or not the shower or the bath still runs: starting it ends an
incident and a cooldown under way, a background goes on, and a
[middle-ground](#the-middle-ground) event with room behind it steps back. From there it is the event the user's own action
places: in water, ended by a chemistry drop, and out of her world story.

Her reply to a yes is one of the moments the `erotic` tone is drawn for
([when she wants you](#when-she-wants-you)), and it carries her picture on the terms of
[the bath's](#a-bath-together): `image` on the request and the composer configured, composed with the
body wash or the hot tub as her state. A decline has neither.

### A meal or a formal dinner

`eat_together` and `formal_dinner`: she invites the user to eat with her, an everyday meal or a
formal dinner. Each has a trigger of its own. The formal dinner's runs just before the trip's:
every pair that meets its bar meets the trip's, so after the trip it would never be asked. The
everyday meal's runs after the trip's. When an earlier kind qualifies on the same turn it goes
first, and its pending ask closes the runway.

**When she asks.** After every judged 1:1 text turn, over the same committed, time-decayed state
and the same clear runway and right session, and never while a cold war is on:

| kind | the pair | tiers | judged turns | her clock | waits |
|---|---|---|---|---|---|
| `formal_dinner` | romantically compatible, read as for the romantic choices | chemistry tier 3 or more | the newest 3 all warm | 17:00 to 21:00 | 14 days from its last answer of any kind |
| `eat_together` | any; the scopes are not read | bond tier 2 or more | at least 3 of the newest 7 with `warmth` 0.45 or more | 11:00 to 14:00 and 17:00 to 21:00 | 3 days from its last answer of any kind |

A *warm* turn is the romantic choices' (`warmth` and `patience` both above 0.7). `eat_together`
reads warmth alone, at 0.45: stored warmth is the judge's level scaled by the pair's chemistry,
and at chemistry 0 the judge's top level reads about 0.487, so a pair whose chemistry never moved
still counts its warmest turns. As for every choice, only judged turns after the session's streak
anchor count.

**What she wants.** Each also waits until she wants it, and neither comes while a negative
feeling is at `high` ([what she wants](#when-she-asks)). `eat_together` comes when `social` reads
`high` as the run of messages began (she has gone without company), or, for a card whose
`gluttony` or `cooking` is `true`, when `indulgence` reads `high`. Such a persona rests with
`indulgence` at `high` ([time between turns](#time-between-turns)), so her meal ask is held by
the hours and the wait. After she has eaten with the user, or accepted a give that eases a craving
([gives move needs](#gives-move-needs)), this half of the want is off until the craving is back:
about 26, 17 and 8.5 hours with one, two, and three or more habit keys `true`. A persona whose only
habit is `gluttony` or `cooking` is off it for about a day; `social` can still bring her to ask. `formal_dinner` comes when `elation` reads `high`.

**Her clock.** The card's `timezone` alone, read when the trigger runs. A card with no valid IANA
`timezone` is asked neither, whatever the request's `user_timezone`. The hours do not follow
`chronotype`. A window includes its first hour and excludes its last: 11:00 to 13:59, 17:00 to
20:59. Outside them the trigger does nothing, and the ask waits for a qualifying turn inside
them. The hours gate the ask, not the answer: an invitation made at 20:30 and accepted at 02:00
starts the meal at 02:00.

**What holds her back.** Neither is asked while a together event is under way or a cooldown runs
(the pair is already doing something), nor while a background other than `traveling_together` is under way
(she is away, ill or apart); a [middle-ground](#the-middle-ground) event that has stepped back
reads as a background here, and a `temp_work` that holds the front holds both back too. Her period holds back neither, and nor does a trip together.
`eat_together` is also not asked when the two of them started a meal together in the last 4 hours:
an `eating_together`, `formal_dinner_together`, `eating_hotpot_together`, `barbecuing_together`,
`eating_seafood_together` or `cooking_together`, in any session of the persona, whoever's ask
placed it. `formal_dinner` does not read those meals. Held back, the ask only waits: nothing is
settled and no cooldown starts.

**The waits.** An answer of any kind, an accept, a decline or an ignore, holds the next ask of
that kind back in the session; a lapse is no answer, so she may ask again on the next turn that
qualifies. Neither cooldown reads the user's own actions: a `treat_meal` accepted more than 4 hours ago does not
hold back her `eat_together`; one accepted in the last 4 hours does, as a meal together
(above).

**Her ask.** It is delivered as every ask is: her words first, then the choice row beside them,
no tier gap, the same 24-hour window and the same `life_choice` field on the affinity delta. Her
ask is generated on the cue
`（你们最近相处得很舒服，你想和对方一起吃顿饭。你决定主动开口，约对方一起吃饭，希望对方给你一个答复。）`
for a meal and
`（你们最近越来越亲密，你很想和对方好好吃一顿正式的大餐。你决定主动开口，约对方一起去，希望对方给你一个答复。）`
for a formal dinner; her replies at resolution use the resolution request's own scopes.

**The answer.** The same endpoint, the same `409` rules and the same response shape.

| path | choice status | cost | what happens | her words |
|---|---|---|---|---|
| accept | `accepted` | none | an `eating_together` or a `formal_dinner_together` of 30 minutes starts now, returned as `event` | a generated reply on `（对方答应了和你一起吃饭，你们现在坐下来一起吃。）` or `（对方答应了和你一起吃正式大餐，你们现在已经入座。）` |
| decline | `declined` | none, for `formal_dinner` too | nothing | a generated reply on `（对方没有答应和你一起吃饭，你有点失落。）` or `（对方没有答应和你一起吃正式大餐，你有点失落。）` |
| ignore | `ignored` | none | nothing | none of its own: the turn runs as any other |
| lapse | stays `pending`, reads as expired | none | nothing | none |

An accept takes nothing and nothing lingers, since the meal is her invitation, not
a give. The event it places moves her state as the meal's kind does
([events move her state](#2-events-move-her-state)).

**The meal.** `eating_together` (和对方一起吃饭) is the kind the user's `treat_meal` and
`ask_treat_meal` place. `formal_dinner_together`
(和对方一起吃正式大餐) is placed by her invitation alone, never by an action. Both are
[cooldowns](#the-cooldown-of-a-together-action) of 30 minutes in the general group, fit
every world and are not in water. Starting either ends an incident and a cooldown under way; a
background under way goes on, and a [middle-ground](#the-middle-ground) event with room behind
it steps back. She does not tell it as an event, since her reply to the yes already
does, and she keeps replying: it is not offline. Neither can be drawn or named in
`kinds`. The engine writes no clothing for the formal dinner: with the
[wardrobe steward](model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) on, the steward
dresses her for it when the conversation says so; without it she wears what she wore.
No picture comes with the accept. Both kinds reach the story director's events, as the user's
general together events do; the choices themselves are not among its choices.

### The arrest

`bail_out`: she has been arrested and asks the user to bail her out. Only a persona who loves
stealing is ever arrested, and only after a `police_encounter`.

**The police come more often.** `police_encounter` weighs 3 times within `short` for a persona
whose `loves_stealing` reads `true`, as her worlds read it: the card's `true`, or an absent key in
`crime_city` ([world rules](#world-rules)). No other persona's weight changes.

**When she asks.** After a judged 1:1 text turn of the user's, where every choice is asked, when
all of these hold:

- her `loves_stealing` reads `true`;
- the newest `police_encounter` of the instance started no more than one hour before the check;
  one that has not started yet does not count;
- that event's roll hits: one event in three, fixed by the event's id, so the same event gives the
  same answer on every turn;
- no `bail_out` was asked in any session of the instance since that event started, whatever became
  of the ask;
- she is not with the user: no together event under way, no cooldown running, and no
  `traveling_together` as her background;
- the deployment has ghosting on (`[tasks.pde_decision].ghosting`, on by default): a decline is
  twelve hours of silence, and a deployment that switched silence off gets no arrest;
- the runway every ask needs is clear ([when she asks](#when-she-asks)): nothing pending in the
  instance, no separation, no date, a 1:1 text session of a genome persona.

It is checked first among her asks, since it has an hour; an ask it writes is pending and closes
the runway for the others. It does not read the relationship: no tier, no scope, no count of judged turns,
and a cold war does not hold it back. The events route writes nothing of it: the police event and
its message are as for any persona, and the hour is counted to the judged turn, so a user who
answers the police message later than that is never asked.

**Her ask.** It is delivered as every ask is: her words first, then the choice row beside them, the
same 24-hour window and the same `life_choice` field on the affinity delta. Her ask is generated
on the cue
`（你刚才被警察拦下问话，结果被抓了。你联系对方，问对方愿不愿意来保释你，希望对方给你一个答复。）`.

**The answer.** The same endpoint, the same `409` rules and the same response shape.

| path | choice status | cost | what happens | her words |
|---|---|---|---|---|
| accept | `accepted` | none | her foreground event ends, but for a `temp_work` and a [middle-ground](#the-middle-ground) event with room behind it; no event is placed | a generated reply on `（对方答应保释你，你被放出来了。）` |
| decline | `declined` | none | a `taken_away` of twelve hours starts at the answer, ending her foreground event, while a [middle-ground](#the-middle-ground) event with room behind it steps back behind it; the choice's `event_id` points at it, and it is returned as `event` | a generated reply on `（对方没有保释你。你被带走了，要关上十二个小时，这段时间你联系不上对方。）` |
| ignore | `ignored` | none | nothing: she is not taken away | none of its own: the turn runs as any other |
| lapse | stays `pending`, reads as expired | none | nothing | none |

Neither answer moves a line of the relationship or its status.

**Taken away.** `taken_away` (被带走了) is a kind the engine places and never draws, as
`taking_space` is: it cannot be named in `kinds` and is never told. It is a `mid` incident of
twelve hours, in every world, and offline for every persona ([offline kinds](#offline-kinds)):
while it lasts she does not reply, no draw happens, as during any incident, and she puts no choice
to the user, as during a separation. After it she reads what the user sent as she does after every
offline stretch:

```
- 刚才：被带走关了一阵，对方那时发来的消息你现在才看到
```

### Where the choice is stored

`engine.life_choices` holds one row per choice: `session_id` (non-null, cascades with the
session), `kind` (`confess`, `partner_up`, `propose`, `break_up`, `sleep_together`,
`fall_asleep_together`, `travel_together`, `bathe_together`, `body_wash_together`,
`hot_tub_together`, `eat_together`, `formal_dinner` or
`bail_out`, and `ask_for_space` on stored rows), `variant` (on a `sleep_together`: NULL for the
ordinary ask, `unprotected` or `angry` for the other two; NULL on every other kind), `status` (`pending`, `accepted`, `declined`, `ignored`), `tier_gap` (set only on stored
`ask_for_space` rows), `asked_at`, `resolved_at`, `message_id` (the ask; set to NULL if the
message goes) and `event_id` (the `traveling_together`, `showering_together`,
`bathing_together`, `body_washing_together`, `hot_tub_together`, `having_sex_together`,
`asleep_together`, `eating_together` or `formal_dinner_together` row an accept wrote, or the `taken_away` row a `bail_out` decline wrote,
NULL on every other path, an accept of a status kind or of `bail_out` included; set to NULL if the
event goes). Expiry is
derived, never stored. `variant` stays in the table: no response, receipt or stream frame carries it. The status and the cold war are not stored here: they sit on the session's
affinity row ([affinity-model.md](affinity-model.md#relationship-columns)).

**Stored data of the ask for space.** Her ask for space (`ask_for_space`) is retired: the engine
writes no such choice and no `taking_space` or `fell_out` event, but rows from earlier stay
readable. A stored `ask_for_space` shows in the history receipts and in the story director's
choices with its outcome; a pending one lapses on its own or is converted by a typed reply at no
cost, and answering it at the endpoint returns `409`. A `taking_space` (说好暂时分开) still under
way keeps her offline like any offline kind until it ends, and her return is then marked in its
choice's session with the two wordings in
[model-config.md](model-config.md#taskspde_decision--opt-in-llm-pde-judge); a `fell_out`
(为分开的事闹得不愉快) reads as any ended incident. Neither kind can be drawn or named in `kinds`.

## Without the LLM judge

| | Without `[tasks.pde_decision].filter_prompt` |
|---|---|
| Needs | none: no state, no lines, `needs: null`, no draw factors; the `mean` tone is drawn in a cold war only |
| Sleep | works by her card's clock: a message wakes her and the reply carries the line, the events route draws nothing inside her window, a woken turn raises no ask but one [out of temper](#out-of-temper), and `GET …/effects` returns `sleep`. There is no state for it to act on |
| The draw | works, with no needs factors |
| An event's message | generated and told as usual |
| `正在经历` and `刚才` | reach replies, `/open` greetings and event messages |
| `[近期事件]` | not rendered: there is no judge to read it |
| Offline kinds | silence turns as with the judge, since the check runs before it: the ghosting switch and the action and forced-image exemptions apply |
| The life choices and the cold war | the triggers read the affinity evaluator's judged turns and patience levels, not the PDE judge. With no state, every condition on what she wants counts as met: `eat_together`, `formal_dinner`, `travel_together`, `sleep_together`, `fall_asleep_together` and `bathe_together` are asked on their other conditions, the card's clock, her bedtime and sex together included ([what she wants](#when-she-asks)); her offer to step the bath up reads no state and is asked as with the judge. An ask [out of temper](#out-of-temper) has two causes left, a bad event and being woken. The user's `propose` and `break_up` keep their status gate, and past it they are accepted |
| Together actions | what comes before the judge still settles, in this order: the rules (the passion gate, the gate of a body wash and a hot tub, a machine's toilet, her world, [a vehicle she is on](#on-the-move) or a `temp_work` that holds the front), her period, the habit roll, the taste roll and the goodwill roll; an action they leave open is accepted, an incompatible pair's other naturism actions included |
| Goodwill | its rolls run before the judge, so they act as with it: an action, an offline text turn and a text turn that may go unanswered are rolled as usual, and it sets the chance of her offer to step the bath up ([goodwill](affinity-model.md#goodwill)) |
| Fame | read and rolled with goodwill as with the judge. Every action past the rules and the rolls is stored as accepted, and each stored answer moves fame as usual, so fame falls only by the refusals of rules and rolls ([fame](affinity-model.md#fame)) |
| A `give` | her world still refuses a weapon it does not have (`gun` in `no_firearms`, `knife` and `gun` in `atlantis`), and the habit roll, the taste roll and the goodwill roll still run, in that order; a give they leave open is accepted |
| `ask_wear` | her world (`unclothed` refuses every one, and `no_underwear`, `no_outerwear` and `leaf_clothes` the styles they rule out), the passion gate of `lingerie` and `sexy_pajamas`, then the taste roll, then the goodwill roll still decide before the judge; an ask they leave open is accepted |
| `smoking`, `alcoholic`, `drug`, `coffee`, `gluttony`, `sugar`, `salty`, `spicy`, `hotpot`, `ice`, `milk_tea`, `cooking`, `diet` | a `false` habit key, or a `true` `diet`, still rolls on a give, or on the together action that counts as one, and can turn it into a refusal, as `loves_money` does on the two asks that she pay; `smoking`, `alcoholic` and `drug` still gate the habit kinds; there is no `indulgence` to return, name or weigh them |

## Code pointers

- `crates/eros-engine-core/src/drives.rs`: the ten dimensions (`Dim`), `params` (where each
  rests and how fast it returns), `level`, `Label` and `Label::deltas`, `apply_deltas` (the
  nominal deltas), `apply_turn` (what a turn's message does) and `advance` (the fold), with the
  constants of habituation, the timing signals, the mood, time away and the unanswered wait.
- `crates/eros-engine-core/src/needs.rs`: `Habits`, `levels`, `voice` and `unvoiced` (the rhythm
  of the needs line), `give_deltas`, `accepted_deltas` and `event_deltas` (the tables),
  `UNPROTECTED_SEX` (the `play` of sex without protection), `bad_feelings` (how many negative
  feelings are `high`), `is_shared_meal` (the kinds that are a meal together), `stored`
  and `snapshot_json` (the stored form), `next_level_change`; `Want` and `wants`, what her asks
  wait for.
- `crates/eros-engine-core/src/sleep.rs`: `Chronotype`, `windows` and `window_at`,
  `asleep_spans`, `run_start` and `arrival` (what a message finds in her window), `status`;
  `near_bedtime`, the hours of her `fall_asleep_together` ask.
- `crates/eros-engine-core/src/pde.rs`: `refuses_give` and `UNUSED_SUBSTANCE_ACCEPT`, the give
  roll; `period_refuses` and `PERIOD_ACCEPT`, the roll during her period; `cycle_lift`, what her cycle
  does to the goodwill roll on a `sex_together`; `together_ruled_out`,
  the passion gate, the gate of a body wash and a hot tub, and a machine's toilet; `guard_ruled_out`,
  the together actions a vehicle or a `temp_work` that holds the front refuses; `world_ruled_out`, what her world refuses, and
  `naturism_taste`, `naturism` as her world reads it; `romance_ruled_out`, the gate of `strip`, of the
  passion attribute and of an `ask_wear` of `lingerie` or `sexy_pajamas`.
- `crates/eros-engine-core/src/goodwill.rs`: `action_roll`, the roll on an action, on goodwill and fame,
  `lift_of` and `accept_chance`, what `fkk` and unprotected sex lift in it, `chance_to_accept`, that
  chance once her cycle is read, `refusal_relief`, what
  comes off the card's refusal of unprotected sex, and `replies_offline`, the roll that answers a
  text turn while she is offline.
- `crates/eros-engine-core/src/fame.rs`: `accept_value`, what an accepted action adds to fame,
  `REFUSE_VALUE`, what a refusal costs it, and `in_roll`, the actions whose roll reads fame.
- `crates/eros-engine-core/src/scope.rs::pair_read`: the pair as what the user starts reads it,
  an incompatible pair at chemistry tier 5 as a compatible one at tier 3.
- `crates/eros-engine-core/src/events.rs`: categories and kinds, per-kind rules, gates, the
  needs and persona factors, `EventKind::fits`, `Setting::class`, `WorldClass` (each class's base
  list) and `Setting::has_bound` (a world's list: the base, what it adds, what it removes),
  `Setting::has_toilets`, `has_firearms` and `has_weapons` (the prohibitions), `Setting::hygienic`,
  `loves_money`, `alcoholic` and `sex_addict` (the key readings), `Setting::clothing_line` and
  `wears` (the clothing lines and the styles they leave), `world_factor` (the weights),
  `Worlds::lives_off_the_land` (the nature class's effects),
  `Worlds` (the one to five worlds of a card: `from_card`, and how several combine) and
  `Setting::is_premise`, `lucky_factor`,
  `just_rained` (thunder's gate), `is_offline` and `is_told`, `slot`, `draw`, `lookback`;
  `EventKind::MIDDLE`, `has_room_behind`, `guards_front`, `arrange` and `background_fits_over`
  (the middle ground: the kinds, whether one gives way or is guarded, where it sits, which
  backgrounds may start over it); `passes_gate` (the gates) and `avoidant_factor`; the
  together-action properties `together_group`, `is_wet`, `clothed_counterpart` and
  `undressed_by_fkk`, `dressing_undress` (the half undress of `doing_makeup` and
  `changing_clothes`), and the
  lists derived from them: `ENDS_ON_CHEMISTRY_DROP`, less a shower and a bath, and
  `HOLDS_BACK_INTIMATE_ASKS`.
- `crates/eros-engine-core/src/types.rs`: `UserAction::together_kind`, `together_group`,
  `group`, `is_passion`, `refusal_lines` and `speaks_emotionally`; `stored_action`, the action
  with its `fkk` as the user row stores it; `WearStyle` and `wear_words`,
  the `ask_wear` styles, their words, their groups and what is kept into the water (`kept_in`).
- `crates/eros-engine-server/src/pipeline/wardrobe.rs`: `asked_wear`, how an accepted `ask_wear`
  dresses its picture; `inherited` and `keeps_into_the_water`, what she keeps on into a wet
  together event.
- `crates/eros-engine-server/src/pipeline/turn.rs`: `TurnFacts::carried_outfit` and `reply_outfit`,
  the outfit a reply carries; `shown_clothing`, the half undress an fkk event adds to it.
- `crates/eros-engine-core/src/cycle.rs`: her cycle, `state`, `next_period_start`, `ovulation_day`,
  `ovulating` and the constants.
- `crates/eros-engine-server/src/routes/session_events.rs`: the events route, the draw's
  inputs, the offline gates, the pause inside her sleep window.
- `crates/eros-engine-server/src/routes/life_choices.rs`: the resolution endpoint.
- `crates/eros-engine-server/src/routes/bff/affinity.rs`: the `life_choice` field on the delta.
- `crates/eros-engine-server/src/pipeline/proactive.rs`: the event message and the choice's
  messages, their cues and their write (`kind_cue`, `find_cue`, `carsick_cue`); `background_state`,
  the opening a background or a middle-ground event that has stepped back gives a cue; `her_picture`,
  her picture on an event message and on an accepted bath or step up from it.
- `crates/eros-engine-server/src/pipeline/life_choice.rs`: the cold war, the triggers and her
  ask (`try_bail` and `arrested` for the arrest), the ignore conversion, the growth scale of a
  cold war; `her_state` and `Her`, her state as the asks read it; `card_hour`, the meal asks'
  clock; `ate_together_lately`, the recent meal that holds `eat_together` back; `sex_to_wash_after`, the bath's trigger;
  `sleep_settled` and `romantic_kind`, which of her sleep asks are open and which one she makes;
  `try_angry`, `angry_enough` and `angry_chance`, her ask out of temper, its causes and its chance;
  `try_step_up` and `step_up_of`, her offer to step it up and the kind each bath leads to;
  `fixed_draw`, the draw a cause or a bath fixes by its id; `held_at_work`, the asks a
  `temp_work` that holds the front keeps back.
- `crates/eros-engine-core/src/relationship.rs`: the statuses, `settle`, `leading_line`, the
  cold-war streak rules and `sleep_ask_is_sex`; `status_ask_streak`, `propose_hits` and
  `cold_war_end_streak`, the counts `avoidant` sets.
- `crates/eros-engine-core/src/scope.rs`: `romance_compatible`, the criterion the romantic
  choices read.
- `crates/eros-engine-core/src/pde.rs::taste_roll`: the roll of the `dance`, `naturism`,
  `risky`, `bet`, `underwear`, `fighting`, `camping`, `sea_activities`, `water` and `jewelry` keys, of `outdoorsy` and of `loves_money`, `loves_stealing` and `loyal` before the judge, and which action reads which key
  (`taste_of`); `fears` and `lowered`, the two fears' step down; `unprotected_taste`, the fold
  of `risky` and `is_virgin` a `sex_together` without protection is rolled on.
- `crates/eros-engine-core/src/effects.rs::is_valuable`: the items `loves_money` reads.
- `crates/eros-engine-core/src/types.rs`: `DanceStyle` and `dance_words`, the styles and their
  words.
- `crates/eros-engine-server/src/prompt.rs`: `strip_rung` and `self_stripped_clothing`, how far an
  accepted `ask_strip` goes.
- `crates/eros-engine-core/src/tone.rs`: `at_work` and `focused_probability`, the chance of a
  `focused` turn; `EroticGate`, `fixed_erotic_probability` and `everyday_erotic_probability`,
  the conditions and the chance of an `erotic` message; `emotional_probability` and its needs
  factor; `mean_cause` and `mean_probability`, why and how often a turn is `mean`;
  `drowsy_probability`, the chance of a `drowsy` turn.
- `crates/eros-engine-store/src/events.rs::just_woke`: whether she just woke beside the user.
- `crates/eros-engine-server/src/pipeline/stream.rs::run_stream`: the read of her state, what
  her night makes of the message (`sleep::arrival`), the turn's own inputs and the write
  (`apply_turn`, `accepted_now`, `QUICK_REPLY_SECONDS`, `HOT_CONVERSATION_MESSAGES`), the
  `[需求]` and `[近期事件]` lines
  (`build_pde_ctx`), the offline branch ahead of the judge, the refusal of a date while a
  `temp_work` holds the front, the give roll's refusal
  (`apply_forced_refusal`), `body_state_frame`.
- `crates/eros-engine-server/src/pipeline/signal.rs` and
  `crates/eros-engine-store/src/chat.rs::label_needs`: the label call after the reply and the
  write of the label onto the stored state.
- `crates/eros-engine-server/src/pipeline/handlers.rs::load_state`: the fold of the newest stored
  state to the reader's moment, with the events and the nights since; `load_state_through`, the
  same from the newest stored state at or before a given row.
- `crates/eros-engine-server/src/prompt.rs`: `needs_line`, `feeling_lines` and `OwnState` (her
  feelings in `[mood]`, the shorter reply, the line of a woken turn), `mean_line`,
  `persona_sleeper` (who sleeps, and which hours), `events_judge_text`,
  `events_reply_text`, `just_now_text`, `persona_traits`, `persona_habits`, the `[character_state]` lines and the
  event lines under `[now]`; `water_clothing`, the engine-written `[此刻穿着]`, and `intimacy`,
  the `[亲密]` section; `COAT_LINE`, `coat_applies` and `is_naked_line`, the coat and the test that
  reads it as naked.
- `crates/eros-engine-server/src/pipeline/stream.rs::coat_over`: when the coat goes on and comes
  off; `crates/eros-engine-store/src/chat.rs::ChatRepo::strip_accepted_between`: the accepted
  `ask_strip` or `strip` it reads.
- `crates/eros-engine-server/src/routes/session_effects.rs`: `GET …/effects`, with `sleep` and
  `changes_at`.
- `crates/eros-engine-server/src/pipeline/voice.rs`: the bootstrap's needs.
- `crates/eros-engine-store/src/events.rs::EventRepo`: `insert`, `insert_preempting_in_tx`,
  `end_foreground_in_tx`, `place_together_in_tx`, `by_key`, `recent`, `current`
  (`CurrentEvents::under` lays an event that starts this turn over them), `backgrounds_at`, `unexplained_offline`,
  `unreturned_separation`, `unresolved_scare`; `started_between` and `incidents_between`, the
  events a fold takes in and the incidents that keep her up.
- `crates/eros-engine-store/src/story.rs::StoryRepo`: `life_events`, `life_choices`, and
  `chat_evidence` without proactive rows.
- `crates/eros-engine-server/src/pipeline/story.rs`: `load_evidence` and the story payload's
  `life_events`, `current_background`, `life_choices`; `pipeline/world.rs::direct_world`: the
  world director's `current_background`; `prompt.rs::event_when_text`: the relative times both
  read.
- `crates/eros-engine-store/src/life_choices.rs::LifeChoiceRepo`: the choice rows, `pending`,
  `resolve_in_tx`, `settled`, `settled_by_her_ask`, `unprotected_settled`, `ordinary_sleep_accepted`,
  `angry_asked_since`, `settled_since`, `answered_since`, `asked_since`,
  `accepted_kind_that_placed` (the ask that placed an event), `streak_anchor`;
  `LifeChoiceKind::step_up_event`, the event her offer starts, and `is_bath`, the kinds whose yes
  carries her picture.
- `crates/eros-engine-store/src/affinity.rs::AffinityRepo`: `persist_life_choice_drop_in_tx`,
  `last_judged_endpoints`, `latest_status_change`, `write_relationship_in_tx`, `set_cold_war`.
- `crates/eros-engine-store/src/chat.rs::ChatRepo`: `set_needs` and `latest_needs`;
  `turn_timing`, `user_message_times` and `last_user_message_at`, the times the timing signals
  and her sleep read; `latest_needs_through` and `user_messages_before`, the reads of her state
  for the asks; `messages_with_user`, the messages an ask out of temper counts; `latest_scopes`,
  the scopes the romantic choices judge a pair by.
- `crates/eros-engine-store/migrations/0000_baseline.sql`: the events and choices
  tables, the needs index, the cycle's index, and the widened affinity
  `event_type` check.
