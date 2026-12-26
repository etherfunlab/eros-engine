# Migrating to v3.3.2: recalled domains, limits in every scope, views by turn, the scan's `basis`, and the world without contraception

**Applies to:**
- callers that send `memory_scope` as `relationship_only`, `neutral_only`, `insights_only` or `none`: the user's stated limits now reach those prompts;
- deployments with `[tasks.view_extraction]`: the order of the view lines in a prompt, and what a full list does;
- deployments whose `[tasks.dreaming_scan]` prompt asks for `basis`: the engine now checks it;
- deployments that want fewer shared memories recalled, or fewer shared memories and views shown;
- downstreams that author character cards, and clients that list the worlds or send `sex_together`;
- crate users of `eros-engine-core`, `eros-engine-store` or `eros-engine-llm`.

No migration, no new required configuration key, and no route, field or response shape is added, removed or renamed.

**Design:** [`2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md`](../superpowers/specs/2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md)

The rules are in:
- [Memory layers](../memory-layers.md#recall) (the recalled domains, [`[limits]`](../memory-layers.md#limits), [what a memory rests on](../memory-layers.md#dreaming));
- [Insights](../insights.md#chat-prompt) (the order of the lines, [room on a full list](../insights.md#operations-and-checks));
- [the model config](../model-config.md#tasksembedding--active) (`recall_domains`, [`recall_chance`](../model-config.md#tasksembeddingrecall_chance--shared-memories-by-chance-opt-in), [`injection`](../model-config.md#tasksview_extractioninjection--views-by-source-and-by-chance-opt-in));
- [life events](../life-events-needs.md#world-rules) and [the character card](../eros-character/eros-character-v1.7.5.md#the-worlds) (the premise).

## What changes without touching anything

- **`[limits]` is in every scope.** Before, `relationship_only`, `neutral_only`, `insights_only` and `none` carried no limits. Now a prompt under any of the six values has the block whenever the user has a limit; its budget, order and wording are the same. Everything else a scope decides is as it was. In voice, the snapshot of a call's first turn holds the limits whatever that turn's scope, and every later turn sends them whatever its own. A call that froze its snapshot before the upgrade keeps that snapshot.
- **View lines are taken by category in turn.** Before, they were taken by level and recency alone, so one category with many views could fill the budget. Now a first round takes the first line of every category the turn may use, a second round the second, and so on, within the same `prompt_chars`. A list that fits the budget whole gives the same lines in another order; a longer one gives other lines. Which categories a scope and an affinity admit is unchanged.
- **A full list makes room for a small category.** Before, an `add` at `max_views` was rejected as `full` once every view was `mid` or `high`. Now, when its category holds at least two views fewer than the largest, the largest category gives up its lowest-level view, the stalest among those, with its evidence. The removal is counted in `evicted` like any other, and a mirror sees it as any eviction, a `view` entry on `GET /svc/v1/rows/deletions`.
- **A `basis` your scan prompt already asks for is checked.** Before, the key was dropped unread. Now a memory whose `basis` is a non-empty array is not written when one element names anything but a row of the user's. The scan's log line `dreaming scan: memories` counts those as `uncited`. A prompt that does not ask for `basis` sees no change.

The example configuration's `max_views` is `99`, from `60`. A configuration of your own keeps its value.

## Opt-in

### `recall_domains`

```toml
[tasks.embedding]
recall_domains = ["everyday"]
```

The shared domains that chat and the world director may recall, out of `romance`, `everyday` and `other`. Without the key, recall is what it was.

- Any other name, a name given twice, or the key on another task refuses to boot.
- A shared row outside the list takes no place in recall. It stays stored, listed, exported and deletable, and the scan goes on writing every domain.
- A user whose shared rows are all outside the list still reads as one who has rows: the prompt does not say she has just met him.
- A stored label is read as the scan files it, so a row under an older label of a listed domain is returned: with `everyday` in the list, one under `lifestyle`, `hobby`, `communication` or `technology`.
- A list never returns a row under one of the seven labels of subjects memory does not keep (`sexuality`, `kink`, `politics`, `religion`, `ideology`, `friendship`, `personality`), nor a shared row that reads as `circumstance` or `health`. All three names is therefore not the same as no key.
- An empty list recalls no shared row.
- `limit` is not a name to list: `[limits]` reads those rows whole, and the director's read keeps them.

To go back, remove the key. No data changes either way.

### `[tasks.embedding.recall_chance]`

```toml
[tasks.embedding.recall_chance]
base_max = 0.7
lift_max = 0.3
```

Each shared memory a turn's recall has chosen is shown with a probability: from `0` on the lowest bond tier to `base_max` on tier 5, in equal steps, plus `lift_max` times the user's fame when that is above `0`. One that loses its roll is left out of that turn, and nothing takes its place. The relationship's raw lines, the situation lines and `[limits]` are not rolled ([the rule](../memory-layers.md#recall)).

- Both keys are required in the table, each from 0 to 1. The values above are the example configuration's, where the table is commented out.
- Without the table nothing changes: every chosen memory is shown.
- With it, a turn that recalls from the shared layer logs `shared memories rolled` at `info`, with `chosen`, `kept` and `probability`.

### `[tasks.view_extraction.injection]`

```toml
[tasks.view_extraction.injection]
base_max = 0.5
lift_max = 0.3
min_sources = 3
```

A view reaches a persona only when that persona is one of its sources, or when it has at least `min_sources` of them. Each view line then chosen for a turn is shown with a probability: from `0` on the lowest chemistry tier to `base_max` on tier 5, in equal steps, plus `lift_max` times the relationship's goodwill when that is above `0`. One that loses is left out of that turn, and nothing takes its place ([the rule](../insights.md#chat-prompt)). A voice call rolls once, on the turn that freezes its snapshot, and keeps the lines that won ([voice](../insights.md#voice)).

- All three keys are required in the table: the first two from 0 to 1, `min_sources` at least 1. The values above are the example configuration's, where the table is commented out.
- Without the table nothing changes: a view needs no source of the persona's, and every chosen line is shown.
- With it, the log line `views read` is written at `info` and carries `loaded`, `eligible`, `chosen`, `kept` and `probability`. A voice call logs `views rolled for the call` at `info` when it freezes its snapshot, with `eligible`, `chosen`, `kept` and `probability`.

### A scan prompt that asks for `basis`

The scan prompt of [`examples/model_config.d/memory.toml`](../../examples/model_config.d/memory.toml) now asks each memory for the rows it rests on, and says that a memory resting on a line of the persona's is not to be written. To have the check with a prompt of your own, take over its `basis` line and the `basis` key of its output example. An element names row 3 as `"#3"`, `"3"` or `3`. The key is still not stored. The check stops a memory that cites the persona's row; it does not stop one that cites the user's row and misstates it.

### The premise `no_contraception` and card 1.7.5

| Where | Value | What it is |
|---|---|---|
| `art_metadata.setting` | `no_contraception` | A premise, a world without contraception: eighty-three worlds in all, twenty-six of them premises. |
| `spec_version` | `"1.7.5"` | Accepted beside `"1"` through `"1.7.4"`; all are read the same way, the new premise included. |

The premise rules no event, action or item in or out. Its scene line is `世界：没有避孕措施的世界`, and it does two things:

- **`pregnancy_scare` weighs three times**, multiplied with the kind's other factors. Who can draw it is unchanged.
- **A `sex_together` is taken in as one with protection**, whatever `protection` the request carries. The field is cleared before the action is stored, so the stored action carries no `protection: false`: the action marker is the plain 想和你上床, `risky` and `is_virgin` are not rolled, and a client that reads the history back finds no `protection` on it. A request with the field is not refused. Actions stored before the card gained the premise stay as they are.

## Deployments

### Rolling back

Run the previous image; no data has to be restored. It ignores `recall_domains`, `recall_chance` and `injection`. It refuses `spec_version` `"1.7.5"` on the BYOC routes and the genome write routes, and reads a stored `no_contraception` as a word it does not know: alone as `modern`, in an array as absent.

## Crate users

`3.3.1` of `eros-engine-core`, `eros-engine-store` and `eros-engine-llm` is yanked on crates.io, and `3.3.2` replaces it. The `v3.3.1` tag, release and image stay.

- `eros-engine-core`: `events::Setting` gains `NoContraception`. `memory_domain` gains `RecallFilter`, `recall_filter` and `known_labels`. The module `chance` is new, with `Chance`, `BOND_RUNGS`, `CHEM_RUNGS` and `shows`.
- `eros-engine-store`: `MemoryRepo::search_profile_grouped`, `MemoryRepo::search_profile_ranked` and `WorldRepo::recent_extracted_memories` take one more argument, `Option<&RecallFilter>`; `None` is what they did before.
- `eros-engine-llm`: `TaskConfig` gains `recall_domains`, `recall_chance` and `injection`, and `ViewSettings` gains `injection`. `ModelConfig::recall_domains`, `validate_recall_domains`, `recall_chance` and `validate_recall_chance` are new, and so are the structs `RecallChanceConfig`, `ViewInjectionConfig` and `ViewInjection` in `model_config`.
