# Memory recall clean-up: no wasted rows, one ranking, and a floor — Design

- **Date:** 2026-12-22
- **Status:** Approved.
- **Type:** Pipeline change. No table, no migration, no HTTP surface change.
  One optional table in the model config (§5.3).
- **Owner:** enriquephl (sole dev)
- **Target:** `eros-engine` —
  `crates/eros-engine-server/src/pipeline/handlers.rs`,
  `crates/eros-engine-server/src/pipeline/voice.rs`,
  `crates/eros-engine-server/src/memory_hygiene.rs`,
  `crates/eros-engine-server/src/prompt.rs`,
  `crates/eros-engine-store/src/memory.rs`,
  `crates/eros-engine-llm/src/model_config.rs`, `docs/memory-layers*.md`,
  `docs/model-config*.md`.
- **Issue:** #747.
- **Code positions:** against `v3.2.0`.
- **Builds on:** `2026-10-27-affinity-gated-profile-recall-design.md` (the recall gate),
  `2026-10-28-memory-2-dreaming-plus-design.md` (`[shared_memories]`),
  `2026-08-09-voice-memory-bootstrap-recall-design.md` (voice recall),
  `2026-09-02-echo-cancellation-plus-design.md` §4.6 (the history window).

## 1. Motivation

Recall takes the nearest K rows whatever their distance
(`MemoryRepo::search`, `MemoryRepo::search_profile_grouped`). It never asks
whether a row is worth its place. Readings are from a replay over a
production deployment's snapshot, registered non-admin users, counts only.

- **The ranking works.** Given a user line, the fact that was extracted from
  it ranks in the first 10 of that user's fact groups in 92% of 3,890 turns
  (median 338 groups). The test is an easy one, since the fact is worded
  close to the line, but it does not point at the embedding model.
- **The profile layer fills its quota with anything.** Two rows from each
  category make about 8 rows a turn. 78% of them score below the 95th
  percentile of random pairs taken from two different users: by similarity
  they cannot be told from a stranger's memory. In 42% of turns no row is
  above that line, and the rows are injected all the same.
- **Relationship rows repeat what the prompt already has.** Of the 3 raw
  lines recalled per turn, 28% are among the user's last 8 lines, most of
  which the history window already carries, and others are a few characters
  long or the same line the user just sent.

The replay used stored document vectors as queries, where the engine embeds
the query with the read model, and it did not apply the affinity gate.

## 2. Decisions

Owner's rulings (2026-12-22):

1. **The raw-line clean-up (§3) ships directly.**
2. **The single ranking (§4) and the floor (§5) are built now and reach
   everyone only after** the floors are calibrated and the owner has read a
   batch of real replies (§7).
3. **Reranking is not in this design.** It waits for the consolidation layer
   over the fact ledger.

Author's calls, open to being overturned:

4. §4 and §5 have one switch, the presence of the config table of §5.3.
   A single ranking without a floor still injects six rows on a turn that
   needs none.
5. A raw line is *short* below 4 letters or digits, the measure and the
   number voice already uses to skip a query
   (`VOICE_RECALL_MIN_QUERY_CHARS`, `voice.rs:46`). A higher bar would throw
   out lines such as 「我分手了」. 9% of stored raw lines fall below 4; 24%
   would fall at 6 or below.
6. *The same line as the query* means equal once only letters and digits are
   compared, case folded. No fuzzy matching.
7. The total for the profile layer is 6 rows on text and 3 on voice, in place
   of 2 and 1 per category.
8. The candidate depth is 30 rows per search.
9. The floors carry the names of the models they were calibrated for, and a
   mismatch refuses to boot.

## 3. Raw lines: skip the ones that add nothing

*Always on.* Applies to rows holding the user's own words: the relationship
layer, and the profile layer's uncategorised fallback (`近况`). Categorised
rows are the dreaming scan's sentences and are not touched here.

The search returns 30 candidates instead of K. Walking them nearest first, a
row is skipped when any of these holds:

1. **In the window.** The row's message is already in the history this
   prompt carries. A raw row has no message id, so the test is by session and
   time: for each session among the injected history rows, take the `sent_at`
   of the oldest *user* message; a row of that session whose `created_at` is
   not earlier is in the window. (The writer runs after the reply, so a row is
   always later than its message, and later than the reply: measured from an
   injected reply, the line just before the window would be skipped too. A
   row written late can be skipped by mistake; that costs one candidate.)
2. **Short.** Fewer than 4 letters or digits, by `recall_query_chars`, after
   removing the `（群聊）` and `用户：` prefixes.
3. **The same line as the query**, or as a raw row already taken, by the
   comparison of decision 6.

The first K survivors are kept, K being what it is today: the tier's K
narrowed by the recall gate. Fewer survivors than K is a valid result, and
so is none.

*Injected history* means what the prompt sends, not what was fetched. On the
1:1 text path that is `select_window`'s output (`handlers.rs:1657`), which
today is computed after recall is rendered; it has to be known before. A row
that was fetched but not injected must stay recallable, or the lines between
the window and the fetch size would be reachable by neither route. A group
turn injects its whole fetch. A date's prompt can carry rows of two sessions,
hence the per-session rule. Voice sessions write no raw rows, so rule 1 has
nothing to match there; rules 2 and 3 apply.

Replay, 2,670 turns of 194 relationships, with two stand-ins for the window
(its real size depends on the character):

| | last 2 user lines | last 8 user lines |
|---|---|---|
| today's rows skipped: window / short / same line | 11.9% / 10.1% / 0.8% | 28.5% / 8.4% / 0.6% |
| rows returned per turn | 2.99 | 2.99 |
| turns where 30 candidates were too few | 0.3% | 0.3% |

So without a floor this rule swaps rows and does not shorten the prompt.

## 4. Profile layer: one ranking, no quota per category

*Behind the switch.* The categorised rows are ranked together, nearest first.

- The gate drops rows whose `domain` it withholds **before** the cap, so a
  withheld row no longer takes a place. On text the gate is known before the
  search, and withheld rows must not use up the 30 candidates either. Voice
  reads the affinity alongside the search, and filters what came back.
- The cap is `gate.profile_k(6)` on text and `gate.profile_k(3)` on voice:
  nothing at tier 1, half at tier 2, all from tier 3.
- Rendering does not change: rows are still grouped under their category
  labels in today's order, nearest first inside a group. A category with no
  row has no heading.
- The fallback to raw rows is still decided on whether the user *has*
  categorised rows, not on whether any survived.

Replay, 1,110 turns of users with at least 20 categorised rows:

| | rows per turn | of them above the random-pair p95 |
|---|---|---|
| today, 2 per category | 8.0 | 1.8 |
| one ranking, first 6 | 6.0 | 2.5 |

## 5. The floor: recall may return nothing

*Behind the switch.*

### 5.1 The rule

A row whose cosine similarity to the query is below its floor is not
injected. The floor applies after §3's rules or §4's gate, before the cap.
The searches return the similarity with each row, which they do not today.

With the p95 floor, §4's replay keeps 2.5 rows a turn and leaves 41% of
turns with no categorised row.

### 5.2 One floor per pairing

Similarity between unrelated texts depends on what is compared with what. For
two unrelated users the replay's p95 is 0.51 between a raw line and a
categorised row, and 0.70 between two raw lines. One number cannot serve
both. There are three pairings:

| Floor | Query against |
|---|---|
| `profile` | categorised profile rows |
| `profile_raw` | uncategorised profile rows, stored as the user typed them |
| `relationship` | relationship rows, stored and embedded with the `用户：` prefix the query lacks |

The figures above come from stored vectors, and the relationship one has the
prefix on both sides. They show that the floors differ; they are **not**
values to ship.

### 5.3 Config

```toml
[tasks.embedding.recall_floors]
calibrated_for = { read = "voyage-4-lite", write = "voyage-4-large" }
profile      = 0.00   # calibrated value
profile_raw  = 0.00   # calibrated value
relationship = 0.00   # calibrated value
```

- **Table absent:** §4 and §5 are off. Recall is today's plus §3. This is the
  default, and `examples/model_config*` leaves it commented out. (`recall`
  alone is taken: it is the voice task's switch.)
- **Table present:** every key is required. A floor must be finite, above 0
  and below 1; `0.00` above is a placeholder that refuses to boot.
- `calibrated_for` must name the models `[tasks.embedding]` resolves to,
  provider included; a slug without `@provider` is Voyage's, as elsewhere. A mismatch refuses to boot and names both sides:
  after a model change the old floors mean nothing, and nothing else would
  say so.

## 6. Two things the change would break

### 6.1 The empty placeholders

`build_prompt` turns an empty profile section into 「（刚认识，还不了解他）」
(`prompt.rs:3469`) and an empty relationship section into
「（还没有专属记忆，慢慢来）」 (`prompt.rs:3476`). Today an empty recall
nearly always means a new user. After §3 and §5 it also means "nothing fits
this line", and the persona would be told she has just met someone she has
known for months.

The placeholder is kept for what it says: the layer holds nothing for this
user or relationship, or the gate did not search it (tier 1). When the search
found rows and none was kept, the placeholder is not shown and that part of
the prompt is left out. No new wording is added. The arc, episodes and
journal moments are unaffected.

### 6.2 Exact ranking

Both raw searches order by distance under a `LIMIT`, so the planner may use
the IVFFlat index, which filters by user only after it has picked its lists.
On a production deployment running the default `ivfflat.probes = 1`, the plan
is exact for the sampled relationships (16 to 1,313 rows) but uses the index
for the raw profile rows of the two heaviest users checked. A deeper `LIMIT`
and §4's new single ranking make that choice more likely.

Every `companion_memories` recall search must rank exactly over the owner's
rows: filter first, then sort. The largest owner in that deployment has about
6,000 rows. A test with a user holding few rows beside many of other users
should return the full K.

## 7. Rollout

1. **Release with the switch absent.** §3, §6.1 and §6.2 are live for
   everyone; §4 and §5 are in the binary and off.
2. **Calibrate** (deployment side). Take recent user lines, embed them the
   way recall does: read model, query input type, no prefix. For each pairing
   score them against rows of *other* users; the floor is the p95. Report
   with it, on the same users' own rows: rows kept per turn, the share of
   turns left with none, and the share of known matching pairs that would
   fall below. If that last share passes 10%, stop and bring it to the owner
   instead of lowering the floor by hand. In the replay it was 9.4% for a raw
   line and the fact extracted from it; pairs that are useful but worded
   differently will lose more.
3. **Read replies.** About 30 real turns, each answered twice by the
   deployment's reply model: recall as in step 1, and with the table set.
   Include turns the floor leaves empty. The owner reads the pairs unlabelled
   and in random order. What would stop the rollout: she sounds as if she had
   forgotten the user. The turns' text stays on the deployment's side.
4. **Test deployment**, then **production**, by adding the table to the
   config. Removing the table is the rollback; no data changes either way.

Steps 2 and 3 make paid calls: the count is stated and approved first.

## 8. Reading it in production

One `info` line per recall, no text: per layer, rows found, skipped by each
rule of §3, withheld by the gate, dropped by the floor, kept, and the best
similarity; and whether the switch is on. It replaces the `debug` lines that
carry part of this today.

## 9. Tests

- Raw rules, pure: a row inside the window skipped and one just before it
  kept; a fetched row the window left out still recalled; the per-session
  cut-off with two sessions; short by letters and digits, with prefixes and
  punctuation not counted; 「我分手了」 kept; the same line with other
  punctuation skipped; the next candidate taking the place; none left.
- Single ranking: three near rows of one category all kept; a withheld row
  taking no place; tiers 1, 2 and 3; the voice cap; today's order and labels
  in the rendered text.
- Floor: a row just below dropped, one at the floor kept, all below gives
  none; the three pairings each reading their own floor; the raw fallback not
  used when categorised rows exist but all fall below.
- Switch absent: categorised rows chosen exactly as before.
- Config: a missing key, a floor out of range, and a model mismatch each
  refuse to boot; a single `model` matches both sides of `calibrated_for`.
- Placeholders: an empty layer shows it; rows found but none kept does not,
  on 1:1 text and on a group seat.
- Exact ranking, as in §6.2.

## 10. Not in this design

Reranking; full-text or hybrid search; another embedding model or dimension;
time decay; importance or access counts; a query built from more than the
user's line; skipping recall for short text queries; a floor for the
journal's two rows, the World memories and the World stories; the grouping
threshold of the fact ledger; storing which rows each turn recalled.

## 11. Left to the builder

- How the window is made known before recall is rendered.
- How `MemoryRow` or the search result carries the similarity.
- How "found but none kept" reaches `build_prompt`.
- The SQL shape that guarantees an exact ranking. Whether the IVFFlat index
  on `companion_memories` still earns its upkeep is a separate question.
- Names.
- Documentation in `memory-layers` and `model-config`, both languages, after
  the code. The first says today that the nearest K rows come back "however
  far".
