# Memory 3.0: Shared and Private Memory — Design

- **Date:** 2026-12-24
- **Status:** Approved by the owner, 2026-12-24. Ships in v3.3.
- **Type:** Pipeline, store, prompt and HTTP surface change for v3.3. One
  migration. The scan, episodes, the journal, the arc and recall keep their
  shape.
- **Owner:** enriquephl (sole dev)
- **Target:** `crates/eros-engine-core/src/{memory_domain.rs (new),scope.rs}`,
  `crates/eros-engine-server/src/pipeline/{dreaming/*,post_process,handlers}.rs`,
  `crates/eros-engine-server/src/{relationship_context,prompt,memory_hygiene}.rs`,
  `crates/eros-engine-server/src/routes/user_rows.rs`,
  `crates/eros-engine-store/src/memory.rs`,
  `crates/eros-engine-llm/src/model_config.rs`, one migration, `examples/`,
  `docs/memory-layers*.md`.
- **Builds on:** `2026-10-28-memory-2-dreaming-plus-design.md` (the scan and
  its layers), `2026-12-22-memory-recall-cleanup-design.md` (recall).
- **Sibling designs of the same release:**
  `2026-12-24-insight-3-0-views-design.md`,
  `2026-12-24-pde-2-0-and-reasoning-readiness-design.md`,
  `2026-12-24-v3-3-migration-baseline-design.md`.

## 1. Why

Memory has two layers and one question decides between them: **if the user
talked to another persona, would they want her to know this?**

Today the answer is not asked. Everything the scan extracts goes to the layer
every persona reads. A user who tells one persona they are a doctor and
another that they are a student has both personas reading both. The identity
may be part of a scene; either way it was said to one of them.

A second path leaks the same way without the scan. Each turn writes the
user's line twice, once for the relationship and once for every persona, and
a persona with no extracted memory to show falls back on the second copy. On
a production deployment 52 users had the conditions for that, 12 of them
with two or more personas.

The scan's domain list was also copied from the insight ledger's, and the two
drifted. Insight 3.0 takes views and sexual preferences for itself, so memory
gets a vocabulary of its own.

## 2. Names

| Name | What it holds | Who reads it |
|---|---|---|
| **Shared memory** | preferences that hold whoever the user talks to | every persona of the user |
| **Private memory** | what belongs to one relationship: what the user told her about their situation, their own lines, episodes, the journal, the arc | that persona only |

In the schema shared memory is a `companion_memories` row with a null
`instance_id` and private memory one with it set, plus the episode, journal
and arc tables. The docs call them the shared and the private layer from this
release; "profile layer" and "relationship layer" are retired as names.

## 3. Goals, non-goals, anti-goals

Goals:

- What the user tells a persona about their situation or health stays with
  that persona, and she has all of it every turn.
- Nothing the user typed reaches another persona except through the scan.
- The scan's vocabulary is memory's own and the engine knows it.
- The user can see and delete situation rows as they can shared ones.

Non-goals: the scan's trigger, the episode, journal and arc formats, the
journal's `realm` (*owner's ruling*: unchanged), similarity floors, a memory
of what the persona said about herself, the group and voice write paths
beyond the one line in §6.

It has failed if a persona cannot recall the job the user told her about, or
if another persona can.

## 4. Decisions

Marked *(owner)* where the owner ruled; the rest is the author's call.

1. *(owner)* Situation (occupation, education, family, money, identity,
   what is going on in their life) is private to the persona who heard it and
   is injected whole, not recalled by similarity and not gated by affinity.
2. *(owner)* Health is private the same way, except allergies and things the
   user does not eat, which are everyday preferences and shared.
3. *(owner)* A limit the user states ("do not do X to me", how they want to
   be addressed) is shared memory in a domain of its own. Every persona gets
   all of them every turn, so it takes effect the first time it is said. It
   is not recalled by similarity and not gated by affinity.
4. *(owner)* The shared copy of each user line is no longer written and the
   fallback that read it is removed.
5. *(owner)* The journal's `realm` stays as it is.
6. The engine routes by domain. The model is not asked which layer a memory
   belongs to, nor whether it is roleplay.
7. Stored rows are moved, not relabelled; their old labels are read through
   a fixed map.
8. Stored shared rows about views and sex stay readable under their present
   gate. No new ones are written.

## 5. The vocabulary

`eros_engine_core::memory_domain::Domain`, six values:

| Domain | Holds | Layer |
|---|---|---|
| `romance` | what the user feels about and expects from this kind of relationship | shared, chemistry tier 2 as today |
| `everyday` | hobbies, daily rhythm, tastes in food and drink, allergies and things they do not eat | shared |
| `limit` | what the user said not to do to them, and how they want to be addressed | shared, **injected whole** |
| `circumstance` | occupation, education, family, money, identity, what is going on in their life | **private** |
| `health` | physical and mental condition, medication, as the user reports it | **private** |
| `other` | what fits none of the above | shared |

The scan prompt asks for one of the six. The engine normalises what comes
back, trimmed and case-folded:

| Label in the reply | Becomes |
|---|---|
| one of the six | itself |
| `career`, `education`, `finance`, `family`, `basic_profile`, `location_culture` | `circumstance` |
| `mental_health` | `health` |
| `lifestyle`, `hobby`, `communication`, `technology` | `everyday` |
| `sexuality`, `kink`, `politics`, `religion`, `ideology`, `friendship`, `personality` | the row is dropped |
| anything else, or none | `other` |

The second and third rows exist so a deployment whose scan prompt is still
the old one upgrades without writing situation rows into the shared layer.
The dropped labels are Insight's ground or nobody's; a dropped row is counted
in the scan's log line.

The prompt no longer asks for `evidence_type`. The engine never read it for
memories and ignores it when present.

## 6. Writing

- **Scan.** A memory whose domain is `circumstance` or `health` is written
  with the scan's `instance_id`; the others are written shared, as now. The
  stored `metadata.domain` is the normalised value.
- **No repeat of a row that is injected whole.** Before a private row is
  written, it is compared with the instance's rows of the same domain; before
  a `limit` row, with the user's `limit` rows. A cosine similarity of 0.96 or
  more with one of them skips the write. The row's embedding is already
  computed at that point. Other shared rows are not compared, as now.
- **Raw lines.** `write_turn` writes the relationship's copy of the user's
  line and nothing else. A group turn writes the copy of each seated member
  and no shared one. One embedding call per turn instead of two on the
  one-to-one path.

## 7. Reading

### 7.1 The situation group

`[shared_memories]` is renamed `[relationship_memories]`: "shared" there
meant shared between the two of them, the opposite of what shared memory
means from now on. Its first group is new:

```
[relationship_memories]
他告诉过你的事：
- …
- …
(arc, episodes, journal hits and his own lines, as before)
```

- Every `circumstance` and `health` row of this instance, newest first, up to
  600 characters; a row that does not fit in what is left is skipped.
- Not a similarity search: a user who says they are tired should meet a
  persona who knows about the night shifts.
- Not gated. She was told.
- It has a budget of its own and is outside the block's 1,200-character
  budget.
- It renders wherever the block renders today, and in the voice bootstrap
  beside the arc. Tones that send only the latest episodes are unchanged. A
  group seat gets none: what the user told one persona is not voiced in front
  of the others.

### 7.2 Limits

A block of its own, in every template that carries a persona's reply,
including the tones that send no `[user_profile]`, and in the voice
bootstrap:

```
[limits]
他说过的界限（照着做，不要主动提起）：
- …
```

Every `limit` row of the user, newest first, up to 400 characters, a row that
does not fit skipped. No gate and no
similarity search: a persona met yesterday reads it too, and the line
above the list tells her to act on it without bringing it up. It follows the
request's `memory_scope` like the rest of shared memory: a request that turns
the shared layer off gets no block. A group seat gets the block. A voice call
sends it on the turns whose scope keeps the shared layer.

### 7.3 Recall

- The private raw-line search excludes categorised rows, which now exist in
  that layer and are already in the prompt.
- The shared search returns categorised rows only, and leaves out `limit`
  rows, which are already in the prompt. The raw fallback, its
  「近况」 group and the `profile_raw` floor are removed; a config that still
  sets `profile_raw` boots with a warning and the key is ignored.
- A user with no extracted shared memory has none until their first scan.
  That is the intended reading of "said to her, known to her".

### 7.4 The gate

The ramp on the shared layer as a whole stays: nothing at tier 1, half the
rows at tier 2, all from tier 3. On top of it, per stored label:

| Stored label | Gate |
|---|---|
| `romance` | chemistry tier 2 |
| `sexuality`, `kink` (stored rows only) | chemistry tier 4 |
| `limit` | none, and outside the ramp (§7.2) |
| everything else shared | none |
| private rows | none |

The bond gates on `family`, `finance`, `health` and `mental_health` go: those
rows are private after the migration.

### 7.5 Other readers

The world director and `GET /svc/v1/memories/changes` read shared rows only,
as now, so a situation never reaches them. The tombstone stream serves bare
ids and now also carries the ids of deleted private rows, which mean nothing
to a mirror that never held them.

## 8. Routes

- `GET /v2/comp/user/{id}/memories` lists extracted rows of both layers. Each
  row carries `instance_id` (null for shared) and `domain` as the map of §5
  reads the stored label; a stored label the map drops (`kink`, `politics`
  and the like, on rows written before this release) is returned as it is.
- `DELETE /v2/comp/user/{id}/memories/{memory_id}` deletes a row of either
  layer and writes the `memory` tombstone.
- Archiving a relationship deletes its private rows, as now; that now
  includes its situation rows.

## 9. Migration

`0105_memory_layers.sql`:

1. Delete shared raw lines: rows with a null `instance_id` and a null
   `category`. Their relationship copies stay.
2. Move stored situation and health rows to the persona who heard them:
   extracted shared rows whose `metadata.domain` is one of `basic_profile`,
   `location_culture`, `career`, `education`, `finance`, `family`, `health`,
   `mental_health` take the `instance_id` of their session. A row whose
   session has no instance stays where it is; one whose session is archived
   is deleted, as an archive would have deleted it.

3. Write a `memory` tombstone for every row step 2 moved or deleted. Those
   rows were served by the export stream while they were shared, and a mirror
   must drop them. Step 1's rows were never exported and need none. A row the
   migration moved keeps its id and its tombstone, and deleting it later
   writes no second one.

Labels are not rewritten. An allergy stored under `health` moves with the
rest; the scan writes the next one as `everyday`.

## 10. Rollout

One pull request for the code and migration, after the reasoning-readiness
plumbing and before the views. Docs in the release's documentation pull
request: `docs/memory-layers*.md`, the scan prompt in `examples/` (the six
domains, no `evidence_type`, allergies named under `everyday`, stated limits
under `limit`, views and sexual preferences named as not memory), `docs/api-reference*`,
and `docs/migrating/v3-3-memory-3-0.md`, which tells a deployment to replace
its scan prompt and to rename the block in any prompt of its own that names
`[shared_memories]`.

## 11. Tests

- The six domains and the map, label by label, including a dropped one.
- One test pins that no memory domain is an Insight category and the
  reverse.
- A scan row lands private for `circumstance` and `health`, shared for the
  rest; a near-duplicate situation row is skipped.
- `write_turn` and the group path write no shared row.
- The situation group: order, the 600-character cut, no gate at tier 1,
  absence when empty, position in the block, the voice bootstrap.
- The limits block: present at tier 1 and in a tone that sends no profile,
  the 400-character cut, absent when the shared layer is off, a
  near-duplicate limit skipped at write.
- Recall: no 「近况」 group under any input; the private raw search returns no
  categorised row; the shared search returns no `limit` row.
- The gate table; another persona's request never returns a private row.
- Routes: both layers listed and deleted; the export stream and the world
  director's read exclude private rows.
- The migration on a database holding each kind of row it touches.

## 12. Not in this design

What the persona said about herself, as a memory of its own; whether part of
`romance` is about one persona and should be private; an earlier first scan
for a new user; similarity floors; relabelling stored rows.

## 13. Left to the builder

Where the duplicate check sits in the scan's write path; the exact query of
the situation group and whether it wants an index of its own; the wording of
the example scan prompt; how the list route orders the two layers.
