# Counting Action Presses for the Kinks Call — Design

- **Date:** 2026-12-23
- **Status:** Draft, waiting for the owner's approval.
- **Type:** Pipeline change for v3.2.2. No table, no migration, no HTTP
  surface change, no model-config key.
- **Owner:** enriquephl (sole dev)
- **Target:** `crates/eros-engine-server/src/pipeline/profile_rebuild.rs`,
  `crates/eros-engine-server/src/prompt.rs`, `crates/eros-engine-store`
  (one read), `crates/eros-engine-core/src/types.rs` (one predicate),
  `docs/insights*.md`.
- **Issue:** #753.
- **Builds on:** `2026-12-21-rebuild-selection-two-calls-and-button-only-turns-design.md`
  (the two calls; a button-only turn is not extracted).

## 1. Why

What a user keeps asking for with action buttons says something about them,
and nothing in the engine can see it. A turn with no typed text no longer
reaches extraction, and a dreaming scan reads one stretch of chat: over 225
scan windows of one heavy button user on a production deployment, an action
pressed five times or more in total appears exactly once in 75% of the
windows it is in. A model asked to find a habit there guesses from one press.
The presses are already stored, so the engine can count them.

## 2. Goals and non-goals

- The kinks call of the profile rebuild reads habits as numbers.
- One or two presses never become a trait.
- What the user typed stays the stronger evidence.

Not here: everyday actions (a gift, a hug, a walk) for any reader; counts in
the chat prompt or the dreaming scan; an endpoint; extraction of button-only
turns; dropping a scan's memory for the rows it cites.

It has failed if a request the persona turned down reads as something that
happened, or if a press reaches a real-life field.

## 3. Approaches

| Approach | Trade-off |
|---|---|
| **The kinks call only** *(owner's pick, 2026-12-22)* | Smallest. `kinks` already has its gate at read time. Everyday habits stay unread, and a count is as fresh as the last rebuild. |
| A template line in the chat prompt | Covers everyday habits and is always current. One more query a turn, the persona may keep bringing them up, and no other reader of the profile sees them. |
| Both | Covers all of it, with two sets of wording and an untested effect on replies. |

Everyday actions are kept out of the reality call: a user who often asks the
persona to go fishing has not said that they fish.

## 4. Design

Everything below is the author's call unless marked.

### 4.1 What is counted

The actions the engine already refuses for a pair that is not
romance-compatible, one count each:

`touch`, `lick`, `french_kiss`, `tease`, `ask_massage`, `strip`, `ask_strip`,
`ask_wear` in `lingerie`, `ask_wear` in `sexy_pajamas`, `sex_together`,
`body_wash_together`, `hot_tub_together`.

`sex_together` is one count that also says how many were asked without
protection. A `name` the user typed is not counted: a turn that carries one
already reaches extraction. The naturism actions are not counted; they carry
no sexual meaning, the last two above excepted.

A press is a user row whose `metadata.action` is one of these, with or
without typed text, in any session of the user: every persona, dates,
archived relationships (their transcript is kept, as their facts are).

### 4.2 When a count is a habit

At least **5 presses on at least 2 different UTC days within the last 60
days**. On a production deployment that passes 11 users, one to four
actions each, and seven for one heavy tester. Days and not
sessions, because a relationship is one long session: 22 of the 57 users who
ever pressed a button have presses in one session only.

The 60 days are the whole of the decay. No weighting; the line gives the
last date.

### 4.3 What a line says

A template, no model. For example:

```
- 和 AI 舌吻：提出 12 次，分 5 天；AI 答应 9 次，没答应 3 次；没答应后在同一会话里又提出 2 次；最近 2026-12-20
- 和 AI 上床：提出 8 次，分 4 天；AI 答应 8 次；其中不戴套 6 次；最近 2026-12-21
```

- A refused press counts as a request, and the line keeps requests and
  accepted ones apart.
- *Asked again* is a refused press followed, in the same session, by a later
  press of the same action. A part that is zero is left out.
- Most presses first, then most recent. At most twelve lines, so no budget.

### 4.4 In the prompt

A third block after the two of today, left out when it has no line. The
prompt is then byte for byte what it is now. The label:

> 【按钮记录】（系统统计：近 60 天里用户点动作按钮向 AI 提出的次数，不是用户的原话）

And one more filling rule, present only with the block:

> - 【按钮记录】只说明用户常主动提出什么，提出不等于发生过。看得出倾向的写成一个短语，不抄次数；与用户亲口说的不一致时，以亲口说的为准；意思已经写过的不再另写。

### 4.5 In the rebuild

- Counted when the rebuild runs, from `chat_messages`. Nothing is stored, so
  there is no second copy to keep right.
- The kinks call is now also made when this block alone has a line.
- A user with an empty ledger is cleared as today, with no count read.
- A failed count read fails the rebuild, which is retried as for a failed
  ledger read.
- A press does not trigger a rebuild. All 11 users above also type, and
  the facts that come of it do.
- **Erasure:** an erased user is not rebuilt, so nothing is counted.
- **Deleting facts:** a count comes from the chat, not from the ledger. A
  user who deletes every fact about a preference may still see it in `kinks`
  while the presses are within the 60 days.

## 5. Tests

- The counted set, over every action variant.
- The line: 4 presses, 5 presses on one day, 5 on two days, a press older
  than 60 days; refused, asked again in the same session and in another one;
  protection; order.
- The read: another user's presses, an archived session, a date's session.
- The rebuild: the block reaches the kinks prompt and never the reality
  prompt; the block alone makes the call; without it both prompts are
  unchanged; an empty ledger still clears.
