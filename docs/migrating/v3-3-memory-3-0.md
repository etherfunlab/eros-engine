# Migrating to v3.3: shared and private memory

**Applies to:**
- deployments whose `[tasks.dreaming_scan]` prompt is their own: it labels memories with a vocabulary that has changed;
- deployments whose own prompt text names `[shared_memories]`;
- deployments with `[tasks.embedding.recall_floors]`;
- every deployment, for what its users will notice: a persona no longer remembers what the user told another one about their work, family or health;
- services that mirror memories through `/svc/v1/*`: one burst of tombstones;
- clients that list a user's memories;
- crate users of `eros-engine-store`'s `MemoryRepo` or `eros-engine-core`'s `scope`.

Migration `0105` belongs to this change. It deletes and moves stored memories, and runs with the other four of the release in one `migrate`.

The other notes for this release: [views, and the end of the fact ledger and the profiles](v3-3-insight-3-0.md), [the judge, the reply's history, chat styles, and running with reasoning on](v3-3-pde-2-0.md), [affinity, judged over several turns](v3-3-affinity-5-2.md), [the migration baseline](v3-3-migration-baseline.md).

**Design:** [`2026-12-24-memory-3-0-design.md`](../superpowers/specs/2026-12-24-memory-3-0-design.md)

The rules are in:
- [Memory layers](../memory-layers.md) (the two layers, the domains, what reaches a prompt);
- [the model config](../model-config.md#tasksdreaming_scan--relationship-scan-opt-in) (the scan's contract, the map of labels);
- [the API reference](../api-reference.md#get-v2compuseruser_idmemories) (the owner's list and delete).

## What to do

1. [Replace the scan prompt](#the-scan-prompt-replace-it) if it is your own.
2. Rename `[shared_memories]` to `[relationship_memories]` wherever a prompt of your own names the section: a persona's system prompt, a prompt trait.
3. Remove `profile_raw` from `[tasks.embedding.recall_floors]`. It is ignored, with one boot notice.
4. Follow [the upgrade, in order](v3-3-insight-3-0.md#the-upgrade-in-order). The backup of its step 6 holds the rows [`0105` deletes](#what-0105-does-to-stored-memories). The list stops every v3.2 instance before `migrate` for this change above all: a v3.2 instance on the migrated schema goes on writing what a user tells one persona to the layer every persona reads, and nothing cleans that up.

### The scan prompt: replace it

The engine decides which personas may read a memory from the `domain` the scan gives it. There are six domains, and the prompt has to explain them:

| `domain` | About | Layer |
|---|---|---|
| `romance` | what the user feels about and hopes for in love | shared |
| `everyday` | hobbies, routine, food and drink, **allergies and what they do not eat** | shared |
| `limit` | what the user said not to do to them, and how they want to be addressed | shared, and sent without a search or an affinity gate, the newest first within 400 characters |
| `other` | none of the others | shared |
| `circumstance` | work, education, family, money, identity, what is going on in their life | private to the persona who heard it |
| `health` | the user's own account of body and mind | private to the persona who heard it |

Any persona of the user may read a shared memory, within the scope of the turn and, except for a `limit`, the affinity. The label is all the engine goes by: a situation the scan labels `other` is shared.

Take the prompt of [`examples/model_config.d/memory.toml`](../../examples/model_config.d/memory.toml) and put your own changes back into it. What is different from the v3.2 example:

- the six domains in place of the old list;
- no `evidence_type`;
- allergies and food under `everyday`, not `health`;
- each stated limit as a memory of its own, under `limit`;
- opinions, beliefs and sexual preferences are not memories and are not to be written, and the line that had adult content recorded like any other is gone;
- events of a roleplay's plot are not recorded, while the identity and situation a user states in play are, by `domain` like any other. The v3.2 prompt took neither as fact and recorded a tendency, labelled `roleplay_expression`.

**An old prompt still works, through a map, and loses something:**

| The label it writes | What becomes of the memory |
|---|---|
| `career`, `education`, `finance`, `family`, `basic_profile`, `location_culture` | `circumstance` |
| `health`, `mental_health` | `health`, an allergy included: private to the persona who heard it |
| `lifestyle`, `hobby`, `communication`, `technology` | `everyday` |
| `romance`, `other` | the same |
| `sexuality`, `kink`, `politics`, `religion`, `ideology`, `friendship`, `personality` | **not written**; the scan's log line counts it |
| any other label, or none | `other`, which is shared |

The prompt of the v3.2 example does not name `limit`, so a deployment that keeps it stores no new limits and `[limits]` stays empty.

## What changes for a deployment nobody touches

- **What the user tells a persona about their situation or health is private to her, as memory.** That covers work, education, family, money, identity, what is going on in their life, body and mind, wherever the scan labels it `circumstance` or `health`. A user may notice that another persona no longer knows their job. Before, every persona could recall it. [The world system](../memory-layers.md#who-else-reads-the-shared-layer) can still carry something of it to others (below).
- **She has it without a search.** Under a `memory_scope` that keeps relationship memory, `[relationship_memories]` opens with `他告诉过你的事：` and what the user told her, whatever the message is about and whatever the affinity: the newest first, within 600 characters, a line that does not fit skipped for the next. A group seat gets none of it, and neither does a reply in the `emotional`, `erotic` or `drowsy` tone.
- **A stated limit is passed on to every persona.** Under a `memory_scope` that keeps shared memory, the block `[limits]` closes the prompt of a reply in every tone, of a message she sends on her own and of a group seat, and is part of a voice call. It holds the newest limits first, within 400 characters, and depends neither on affinity nor on what the message is about. A limit told to one persona in private is therefore passed on to the others. Limits heard before the upgrade keep the label they were stored with and are not in the block until a scan hears them again.
- **Raw lines are private.** What the user typed is kept once, for the persona it was typed to, and in a group once for every seated member. Before, a second copy could be recalled by every persona, and stood in for memory when there was none. A user whom no scan has read yet has no shared memory at all.
- **What is typed to one persona can still reach the others.** The main way is [views](v3-3-insight-3-0.md#what-changes-for-a-deployment-nobody-touches): with `[tasks.view_extraction]` on, how the user regards people and things is read from what they type to any persona, and any persona of theirs can use it, within the gates ([where views are read](../insights.md#where-views-are-read)). A group seat still recalls the lines the user typed to her one to one. With World Stories on, a persona's story is written from her chat with the user and can colour what the others are told. And the scan's label alone decides the layer, so a situation the model files under `other` is shared.
- **The world director reads shared memory, limits included.** For a user enrolled in the world system, each of its rounds reads their 15 newest shared memories, with no affinity gate and whatever `memory_scope` the user's turns carry. It reads no private memory. What it writes reaches the personas through `[world_memories]` and in [two other ways](../memory-layers.md#who-else-reads-the-shared-layer).
- **Fewer gates.** The bond line gates no kind of memory. `family` opened from bond tier 3, and `finance` and `health` from tier 4; those memories are private now and are not gated. `romance` still waits for chemistry tier 2, and stored `sexuality` and `kink` rows for tier 4. How much shared memory a turn recalls still follows the higher tier.
- **A repeated situation, health memory or limit is not stored.** One at a similarity of 0.96 or more to a stored one of the same layer and domain is not written. Memories of the other domains are not compared.
- **A voice call keeps a copy.** Its first turn freezes the situation and health lines, the limits, the arc, the views and the end of the previous call into the session's metadata. Every later turn of the call sends the frozen situation lines and arc, whatever that turn's `memory_scope`; the views and `[limits]` are checked against each turn's scope again. The copy stays after the call, also when a memory or view in it is deleted or the relationship is archived. Only an erase removes it.
- **More arcs are accepted.** A rewrite of the relationship's arc is told the length it must have, and one the engine refuses is asked for once more in the same run. An arc run can bill two calls. `relationship_scan_events.reject` keeps the first refusal, also when the second reply was accepted.

Tell your users who learns what they say about their life, that a limit is passed on, and that views are read from [lines they type](../insights.md#what-is-read) to any persona and can be used by all of them. The insight guide lists [what to tell them about views](v3-3-insight-3-0.md#what-changes-for-a-deployment-nobody-touches).

## What `0105` does to stored memories

| Rows of `engine.companion_memories` | What happens | Tombstone |
|---|---|---|
| The shared copy of each typed line (`instance_id` and `category` both `NULL`) | Deleted. The persona's own copy stays. | none |
| Shared, labelled `basic_profile`, `location_culture`, `career`, `education`, `finance`, `family`, `health` or `mental_health` | Moved to the persona of the session it was heard in. | `memory` |
| The same, when that session is archived | **Deleted**, as archiving the relationship deletes a private memory. | `memory` |
| The same, when that session has no persona (a group's) | Left shared. | none |
| Every other shared row | Left as it is. Stored opinions stay recallable; no new ones are written. | none |

Labels are not rewritten, so a stored allergy labelled `health` is treated as the table says. It becomes private to the persona it was said to, unless that session is archived, when it is deleted, or has no persona, when it stays shared. Where it moved or went, the other personas no longer remember it until the user mentions it again and a scan with the new prompt files it under `everyday`.

## Added

| Where | What |
|---|---|
| `GET /v2/comp/user/{user_id}/memories` | Both layers. Each row gains `instance_id` (`null` for a shared memory) and `domain`. |
| `DELETE /v2/comp/user/{user_id}/memories/{memory_id}` | Deletes a memory of either layer. |
| the reply prompt | `[limits]`, and the group `他告诉过你的事：` in `[relationship_memories]`. |
| `engine.relationship_scan_events` | `reject`: `too_long`, `shrunk`, `opening_missing` or `opening_too_long`, else `NULL`. |

## Clients

- The memories list now holds what the user told each persona in private. Group the rows by `instance_id`, and show `null` as shared: any persona may read it, which does not mean each of them has.
- The delete removes the memory and not the line it came from: the persona it was said to can still recall that line, and the arc, the episodes and the journal can hold the same thing. A voice call in progress goes on using the copy it froze, and that copy stays on the session after the call, until the user is erased.

## Mirrors

`GET /svc/v1/memories/changes` serves shared memories only. Private ones are in no export.

**A mirror of memories reads three streams**: `memories/changes`, `rows/deletions`, and the stream of erased users on `GET /svc/v1/insights/deletions`. An erase writes no `memory` tombstones, so without the third a mirror keeps an erased user's memories. On an erasure drop everything it holds for that user.

**The migration writes one burst of tombstones.** The extracted memories `0105` moved or deleted had been served by `memories/changes`, so each gets a `memory` entry on `GET /svc/v1/rows/deletions`, and all of them carry the same `deleted_at`. The shared copies of typed lines it deleted get none: they were never exported. Read the stream to its end after the upgrade and drop those ids. Page by both fields: send `next.deleted_at` as `since` and `next.id` as `after_id`, both unchanged. When the burst is longer than one page, a client that leaves out `after_id`, or cuts the timestamp to milliseconds, fetches the same page forever.

An owner's delete of a private memory writes a `memory` tombstone too, usually with an id the mirror never saw. For a row `0105` had moved, the migration's tombstone stands and no second one is written.

Skip a `kind` the mirror does not hold. For a kind it does hold, keep every `id` as deleted, also one it has no row for, so that a page of changes fetched earlier cannot bring the row back. The other streams are in [the insight guide](v3-3-insight-3-0.md#mirrors).

## Deployments

The steps are in [the upgrade, in order](v3-3-insight-3-0.md#the-upgrade-in-order).

### Rolling back

There is no way back to a v3.2 image without a restore from backup, because `0105` and `0107` delete rows ([rolling back](v3-3-insight-3-0.md#rolling-back)). Returning to an old scan prompt needs no image change: the map above reads it.

## Crate users

- `eros-engine-core`: `memory_domain` is new (`Domain`, `normalise`). `scope::RecallGate::OPEN` is new, and `scope::IntimateField::MEMORY_DOMAINS` goes from seven names to three.
- `eros-engine-llm`: `RecallFloors` loses `profile_raw`, and it is an `Option` on `RecallFloorsConfig`.
- `eros-engine-store`:
  - `MemoryRepo::list_profile_owned` and `delete_profile_owned` are `list_extracted_owned` and `delete_extracted_owned`, over both layers;
  - `MemoryRepo::search` takes an `instance_id: Uuid`, no longer an `Option`: there is no shared raw line to search;
  - `MemoryRepo::nearest_extracted`, `situation` and `limits` are new;
  - `ScanEventInsert` gains `reject`.
