# Rebuild selection, two rebuild calls, and button-only turns — Design

- **Date:** 2026-12-21
- **Status:** Approved
- **Type:** Pipeline change for v3.2.0. No table, no migration, no HTTP
  surface change, no model-config change.
- **Owner:** enriquephl (sole dev)
- **Target:** `eros-engine` — `crates/eros-engine-server/src/pipeline/profile_rebuild.rs`,
  `crates/eros-engine-server/src/pipeline/post_process.rs`,
  `crates/eros-engine-server/src/prompt.rs`,
  `crates/eros-engine-store/src/human_insight.rs`,
  `crates/eros-engine-store/src/human_fact.rs`, `docs/insights*.md`.
- **Issue:** #730.
- **Builds on:** `2026-10-26-insights-2-0-design.md` (the ledger and the
  derived profile), `2026-11-10-row-deletion-and-deletion-stream-design.md`
  (the claim token, clearing a profile), the fact-group design (#574).

## 1. Motivation

The fact ledger (`engine.human_facts`) is written per turn and is only
deduplicated by exact text and by same-sentence grouping. Two readers cannot
take a heavy ledger. Readings are counts from a production deployment.

- **`profile_rebuild` reads a prefix.** `render_ledger` ranks rows by
  `occurrences`, then `last_seen_at`, and stops at 16,000 characters. 53
  registered users' ledgers exceed that. On the two heaviest, 3.5% and 5.4%
  of the rows get in; of the reality-side facts labelled `stable` or
  `ongoing`, 1 row and 0 rows. One of those profiles has 6 of 19 fields
  filled, the other only `kinks`.
- **Roleplay leaks into reality fields.** The rule that
  `roleplay_expression` evidence may only enter `kinks` is one sentence of
  the prompt. The write-time guard only acts when the whole ledger is
  roleplay. On the heaviest ledger all 9 `interests` and 4 of 8
  `personality_traits` carry a roleplay note.
- **Button-only turns feed extraction.** When the user presses an action
  button and types nothing, the user line `insight_extraction` reads is the
  marker the engine itself built. 94% to 100% of those calls return a fact.
  On the heaviest ledger 1,007 of 1,599 rows written since launch come from
  such turns, and they are more than half of its rows with
  `occurrences > 1`, the thing the rebuild ranks by.

What this is not: a consolidation layer over the ledger. The ledger keeps
growing per turn after this change; the rebuild stops being blind to most
of it, and the one source of rows that says nothing about the user is shut.

## 2. Decisions

Owner's rulings (2026-12-21):

1. **The second call reads both kinds of evidence about sex.** Splitting the
   rebuild into a reality call and a roleplay call, taken literally, would
   keep what a user said in their own voice about their preferences out of
   `kinks`: the reality call may not write that field and the roleplay call
   would not see those facts. On the ten heaviest ledgers there are 9 to 274
   such groups each. So the second call (the *kinks call*) reads the
   reality-evidence groups of the `kink` and `sexuality` domains, with a
   budget of their own, and the roleplay groups, with theirs. `kinks` keeps
   today's meaning: stated preferences as they are, roleplay items marked
   「角色扮演中」.
2. **Each half is written on its own.** The profile is two halves: every
   column but `kinks` (the *reality half*), and `kinks`. A call that
   succeeds replaces its half; a call that fails leaves its half as stored.
   The rebuild then counts as failed and goes through the existing bounded
   retry, which runs both calls again.
3. **A custom action is not a button.** A turn with no typed text whose
   action is `custom` or `custom_together` still reaches extraction: the
   action's text is the user's own words. Only a turn whose marker the
   engine built whole is skipped. *(author's reading of that reason)* The
   same holds for an action that carries a `name` the user typed: a named
   gift, outfit, dance or act (§3).

Author's calls, open to being overturned:

4. Budgets: reality call 16,000 characters; kinks call 4,000 for its
   reality-evidence part and 8,000 for its roleplay part. The 16,000 and
   8,000 come from a replay over the 53 over-budget ledgers (§4.5). The
   4,000 is not replayed: it is sized so that the long-term groups of that
   kind fit on every one of the ten heaviest ledgers (the largest set
   renders to about 700 characters) with room for the most-repeated others.
5. The two calls of a rebuild run concurrently and both resolve the
   `profile_rebuild` task block. No new task, no new config key.
6. One `profile` audit row per model reply, as today; the two rows of one
   rebuild share a `run_id`, and each says which half it is in a `_half`
   key the engine adds to the stored payload (§5.5).
7. The prompt wording in §6.
8. A group that does not fit the remaining budget is skipped and the walk
   goes on (today the first row that does not fit ends it). The replay
   was run this way.
9. `mental_health` is kept only when a *reality* row of the `health` or
   `mental_health` domain exists (today: any row).

## 3. Button-only turns do not reach `insight_extraction`

`pipeline/post_process.rs`, `run_with`.

A user turn is *button-only* when all three hold:

- the event carries an `action`;
- the user's own `content`, trimmed, is empty;
- the action carries no words the user typed: it is neither
  `UserAction::Custom` nor `UserAction::CustomTogether`, and it has no
  `name` that is non-empty after trimming (`Give`, `AskWear`, `AskDancing`,
  `DanceTogether`, `DanceNakedTogether`, `SexTogether`; any variant that
  gains typed text later belongs here too, so the test walks the variants).

On a button-only turn `fut_insight` makes no `extract_insights` call: no
model call, no `human_insights_events` row, no ledger row, no bump of the
rebuild counter.

Only this reader changes. `user_msg` still carries the marker into the
memory write, the affinity evaluation, the character-side extraction and
the scene secretary, as `2026-10-05` §5.3 set out. A refused action is
skipped like an accepted one: the rule reads the turn, not the verdict.

The group turn is untouched: a group event is built with no action, so
its `user_msg` never is a bare marker.

Not here: writing action counts as facts; stripping the marker from a turn
that has both an action and typed text.

## 4. Selection

`pipeline/profile_rebuild.rs`. `render_ledger` and `LEDGER_BUDGET_CHARS`
are replaced.

### 4.1 The unit is the group

The rebuild still reads the user's rows with `HumanFactRepo::list_for_user`
and folds them into `FactGroup`s in memory (rows sharing a `group_id`,
ordered as `FactGroup` documents: most `occurrences` first, then earliest
`first_seen_at`, then `id`). One group renders as one line.

| Line part | Taken from |
|---|---|
| content, `evidence_type` | the representative (`facts[0]`) |
| domain (which `##` header it sits under) | the representative |
| `persistence` | the strongest among members: `stable` > `ongoing` > `unknown` > `transient` > `one_off` |
| occurrences, session count, recurrence | `FactGroup::occurrences`, `session_count`, `recurrence` (sums over members) |
| last seen | `FactGroup::last_seen_at` |
| member count | appended as `；组内 M 条` inside the closing bracket when `M > 1` |

The rest of the line is today's `ledger_line` format, labels printed as
their literal codes.

A group is *roleplay* when `FactGroup::roleplay()`; otherwise *reality*.
Placement never crosses that line, so every member agrees.

### 4.2 Admission

A selection walks an ordered list of groups against a character budget,
counting each line plus its newline, and a `## domain` header the first
time a domain appears (today's `line_cost` arithmetic, the joined output
having no trailing newline). A group whose cost does not fit is skipped
and the walk continues. Output: domains in the order their first group was
admitted, lines in admission order. A selection also reports whether every
candidate group was admitted (*complete*), for §6.

### 4.3 The reality call's input — 16,000 characters

Candidates: every reality group. Stages, in order:

1. **Long-term.** `stable` groups, then `ongoing` groups; inside each by
   session count descending, then last seen descending.
2. **Domain floor.** For each domain other than `other`, in alphabetical
   order, round-robin (every domain gets its first before any gets its
   second): bring the number of admitted groups in that domain up to 3.
   Candidates are the domain's `unknown` groups followed by its
   `transient` / `one_off` groups with a session count of 2 or more, each
   run ordered as in stage 3. A slot goes to the domain's first candidate
   that fits.
3. **The rest of `unknown`**, by session count descending, occurrences
   descending, last seen descending.
4. **`transient` and `one_off`**, same order.

### 4.4 The kinks call's input — two blocks

- **Stated** (4,000 characters): the reality groups whose domain is `kink`
  or `sexuality`. Order: `stable`, `ongoing`, `unknown`, then
  `transient` / `one_off`; inside each by session count descending,
  occurrences descending, last seen descending. No floor.
- **Roleplay** (8,000 characters): every roleplay group, by session count
  descending, occurrences descending, last seen descending.

The two blocks are selected and rendered separately, each inside its own
budget; an unused remainder does not move to the other block. The same
reality group may appear in both calls' inputs.

### 4.5 Replay readings behind the numbers

Over the 53 over-budget ledgers of a production deployment:

| Rule | Reading |
|---|---|
| Group as the unit, nothing else | users whose long-term reality facts all fit go from 5 / 52 to 8 / 52: not enough alone |
| Group labels | groups whose members disagree on `persistence` are 1.82% |
| Reality budget 16,000 | the largest long-term reality set renders to 14,844; all 52 / 52 fit, at 12,000 it is 50 / 52 |
| Roleplay budget 8,000 | 65 to 83 roleplay groups on each of the ten heaviest ledgers |
| Floor of 3 | worst reality-domain coverage 72.2% → 77.8%; no long-term group evicted |
| Session count as a sum over members | against a distinct-session count the coverage figures are nearly identical |
| Input stability, a typed-text-heavy ledger, last 20 rebuilds | Jaccard overlap of consecutive inputs: median 0.82 and reality-side minimum 0.43 today; 1.00 and 1.00 with this selection |

## 5. Two calls, two halves

### 5.1 Which calls are made

Each call has its candidate groups: the reality groups for the reality
call (§4.3); for the kinks call, the reality groups whose representative's
domain is `kink` or `sexuality` together with the roleplay groups (§4.4).
Today's rule (a ledger of nothing but `transient` facts never repeated
across sessions supports no field, so no call is spent) applies to each
call over the rows of its candidate groups: a call is made when one of
those rows is usable, by the row-level test of today. A call with no
candidate group is therefore never made.

A call that is not made clears its half and writes no audit row. An empty
ledger, as today, clears the profile with no call.

### 5.2 What each reply may write

- The reality call's reply goes through `project_profile`; its `kinks` is
  then emptied whatever the model returned, and the `mental_health` guard
  (decision 9) applies.
- The kinks call's reply goes through `project_profile`; only its `kinks`
  is kept.

The roleplay-only-ledger guard of today is removed: no roleplay row is in
the reality call's input, and nothing the kinks call returns outside
`kinks` is read.

### 5.3 Per-half result

| The call | Its half |
|---|---|
| not made | cleared |
| replied with a usable projection | replaced |
| replied with an object that projects to nothing | cleared |
| no reply, or a reply that is not a JSON object | left as stored |

### 5.4 The write and the outcome

Both halves are written in one transaction under the claim check that
`replace_profile_if_claimed` does today (the state row locked, the token
compared). `HumanInsightRepo` gains the write that takes, for each half,
replace / clear / keep. A write that would only clear never creates a
profile row. A claim that is gone writes nothing and the rebuild returns
`None`, as today.

When both calls failed both halves are kept and the write changes no
row, but it still checks the claim; the outcome is `Failed` when the claim
holds.

`RebuildOutcome`:

- `Failed` when either call failed (its half left as stored). The other
  half is still written. The counter is kept and the bounded retry applies;
  `strike_out_clear` is unchanged and clears the whole profile.
- otherwise `Ok` when at least one half was replaced;
- otherwise `Empty`.

### 5.5 Audit

`record_generation` runs once per call, task `profile_rebuild`.

One `human_insights_events` row of stage `profile` per model reply. Its
status describes its own half: `ok` (replaced), `empty` (the object
projected to nothing), `parse_error`. The payload is what it is today (the
model's object as returned, or the parse-error object) with one key added
by the engine: `"_half": "reality" | "kinks"`. The rows of one rebuild
share one `run_id`, so a reader counts rebuilds by `run_id`.

When the rows are written:

- the claim held at the write: every row of the rebuild is written after
  it, the `parse_error` row of a failed half included;
- the claim was gone: no row is written, so nothing is recorded under a
  user who was erased meanwhile. That holds when both calls failed too.

A call that got no reply writes no row, as today.

## 6. Prompts

`prompt.rs`. `PROFILE_REBUILD_SCHEMA` and `profile_rebuild_prompt` become a
reality pair and a kinks pair. Neither says the input is the whole ledger.

**Reality prompt.** Opening:

> 以下是【真人用户】证据账本中的现实事实，按领域分组（## 领域）；每行是一条事实（意思相同的说法已并成一行），附证据类型、持久性、出现频次与最近出现日期：

followed, only when the selection is not complete, by

> （账本较长，以上是按重要性选出的一部分，不是全部。）

The schema is today's without the `kinks` key, without the two `kinks`
rules and without the `roleplay_expression` rule; the array rule names
three arrays. The sentence 「账本是你掌握的关于该用户的全部信息。」 becomes
「上方列出的事实是你填写的唯一依据。」.

**Kinks prompt.** Two labelled blocks, either of which may be absent:

> 以下是【真人用户】在性与亲密偏好方面的证据，分两部分，各按领域分组（## 领域）；每行是一条事实（意思相同的说法已并成一行），附证据类型、持久性、出现频次与最近出现日期。
>
> 【现实中的表述与行为】
> …
>
> 【角色扮演中的表现】
> …

with the same incompleteness line when either block is not complete. Its
schema has the one key `kinks`, and the rules that bear on it: the subject
is the user and never the AI companion; fill only what the lines support;
the `transient` rule; keep the concrete play and role and do not flatten
it to a label; an item whose evidence is `roleplay_expression` says
「角色扮演中」 in its phrase; at most 12 items, no repeats in other words;
one compact JSON object, `{}` when nothing can be written.

The tests that pin the schema today (array cap stated, education codes,
no retired keys, no slot copied back) are kept against the pair they
apply to.

## 7. Tests

- Selection, pure: the four stages in order; long-term groups admitted
  ahead of a more-repeated `unknown`; the floor reaching a small domain and
  never admitting `other` or a single-session `transient`; skip-and-continue
  on a group that does not fit; budget arithmetic with headers; the group
  line (strongest persistence, summed counts, member count); the kinks
  call's two blocks and their separate budgets; *complete* reported.
- Rebuild, against a mock model that answers the two calls apart: a mixed
  ledger makes two calls and the reality request carries no roleplay line;
  a reply that returns `kinks` from the reality call, or other fields from
  the kinks call, writes neither; a stated preference of the `kink` domain
  reaches the kinks call; one call failing writes the other half, keeps
  the stored half and returns `Failed`; a half whose call was not made is
  cleared; the audit rows and their shared `run_id`; the existing claim,
  erase and strike-out tests still hold.
- Post-process: a button-only turn makes no extraction call; a turn with an
  action and typed text does; a `custom` action with no typed text does;
  so does an action with a typed `name`. `carries_user_words` matches
  every `UserAction` variant by name, so a new one has to be placed on one
  side before it compiles.

## 8. Readings after release

- No `human_insights_events` row of stage `facts` for a button-only turn.
- On over-budget ledgers, reality fields such as occupation, family and
  relationship history have values again.
- No roleplay-noted item in `interests` or `personality_traits`.
- `kinks` still carries items without the roleplay note where the user
  stated a preference.

## 9. Not in this design

A consolidation layer over the ledger, extraction that sees existing
entries, writing the ledger per scan instead of per turn, the grouping
threshold, carrying the previous profile into a rebuild, action counts as
facts, and rebuilding the profiles of users who have stopped writing (a
rebuild still runs only when a user has pending facts).

## 10. Left to the builder

- Where the fold from rows to `FactGroup`s lives and the shape of the
  per-half write in `HumanInsightRepo`.
- Names of the constants, of the selection functions and of the two prompt
  pairs.
- How the mock tells the two calls apart in tests.
- The kinks schema's rules reuse today's Chinese sentences from
  `PROFILE_REBUILD_SCHEMA` where one exists; the new sentences of §6 are
  shown to the owner before the code carrying them merges.
- The documentation (`docs/insights.md`, `docs/insights.zh.md`, and any
  page that names the 16,000-character budget or the single call) goes in
  its own pull request after the code.
