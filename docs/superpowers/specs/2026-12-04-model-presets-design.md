# Model presets — Design

- **Date:** 2026-12-04
- **Status:** Approved
- **Type:** Engine change, config only. One new top-level config section and
  one new key on task and tier blocks. No migration, route, frame or field.
  A config that does not use the new keys loads and resolves as before.
- **Owner:** enriquephl (sole dev)

## 1. Intent

A deployment's model config repeats the same primary model and fallback chain
across many `[tasks.*]` blocks. The bundled example writes one pair eleven
times; a production deployment writes one pair nine times. Swapping a model
version means editing every copy, and a missed copy keeps running the old
model without any error.

A **model preset** names a `model` + `fallback` pair once. A task block either
refers to a preset or writes its own `model` / `fallback`.

```toml
[model_presets.judge]
model    = "provider/judge-model"
fallback = ["provider/backup-a", "provider/backup-b"]

[tasks.pde_decision]
model_preset = "judge"
temperature  = 0.2

[tasks.arc_rewrite]          # no preset: written out as today
model    = "provider/other"
fallback = ["provider/backup-a"]
```

## 2. Goals, non-goals

- **Goals:**
  - one place to change a model pair shared by several tasks;
  - reading one task block is enough to know where its models come from:
    either the preset it names or the two keys it writes.
- **Non-goals:**
  - A preset holds no `temperature`, `max_tokens`, `retry_depth` or sampling
    key. Tasks that share a model pair differ on all of these.
  - No per-field override of a preset. A block that needs a different
    `fallback` writes both keys itself.
  - No preset that refers to another preset.
  - The preset name is not recorded in any audit row; rows keep the model id.

## 3. Approaches

- **A — expand at load (chosen).** After the TOML is parsed, one pass copies
  each preset's `model` / `fallback` into the blocks that name it. From then
  on the config in memory is what it would be had the two keys been written
  by hand, so every resolver and every existing boot check works unchanged.
  Cost: a later boot check that rejects a model id names `[tasks.x].model`,
  not the preset the id came from.
- **B — look the preset up at each read.** `resolve()` and the four places
  that read `task.model` / `task.fallback` directly (`validate_providers`,
  `validate_voice_model`, `validate_speech_model`, `resolve_embedding`) each
  consult the preset table. Errors could name the preset, but every present
  and future reader has to remember the lookup, and one that forgets fails
  silently.
- **C — template the config at deploy time.** Rejected: TOML has no reference
  syntax, so this lives outside the engine and other deployers get nothing.

## 4. Design

### 4.1 Config shape

- `[model_presets.<name>]` holds `model` (required, non-empty) and `fallback`
  (optional). Both take the shapes they take on a task block: `model` is a
  fixed id, a round-robin array or a weighted table; `fallback` is a string
  or an array. Any other key in a preset refuses to load.
- `model_preset = "<name>"` is accepted on `[tasks.<name>]` and on
  `[tasks.<name>.tiers.<tier>]`.

### 4.2 Expansion

Expanding a block equals writing the preset's two lines into it:

- `model` is copied. `fallback` is copied when the preset has one; when it
  has none the block's `fallback` stays absent and the existing rules for an
  absent `fallback` apply (a tier inherits the task's, a task takes
  `defaults.fallback_model`).
- Each block that names a round-robin preset counts on its own, as hand-written
  copies would.
- A tier block's preset replaces the task's models for that tier under the
  existing tier-over-task precedence. Nothing new is added to that precedence.
- Expansion runs inside the loaders (`from_toml_str`, and so `from_toml_file`;
  `from_toml_dir`) before they return, so the boot checks in `main.rs` see the
  expanded config. A failure is a load error.

### 4.3 What refuses to load

Each message names the block and, where there is one, the preset.

- A block has `model_preset` together with its own `model` or `fallback`.
  An explicit empty `fallback` (`""` or `[]`) counts as its own.
- `model_preset` names a preset that is not defined.
- A preset has no `model`, an empty `model`, or an unknown key.
- `[tasks.embedding]` has `model_preset`. Its model is a read/write pair and
  it accepts no fallback.

Existing checks apply to the expanded values without change: `chat_voice` and
`chat_speech` still need a single fixed id, provider suffixes are still
checked, and a tier block under a task that takes no tier still refuses to
boot.

A preset no block refers to is allowed, and only its shape is checked.

### 4.4 Directory mode

`[model_presets]` is a top-level key other than `tasks`, so the existing merge
rule already requires the whole section to come from one file. No merge code
changes. A task in any file may name a preset defined in another.

### 4.5 Examples and docs

- `examples/model_config.toml`: the eleven tasks that share the same model
  pair use one preset. `examples/model_config.d/` gets the same change, with
  the section in a new `presets.toml`, and its README table gains the row.
  `example_config_dir_matches_the_single_file_example` keeps the two equal.
- `docs/model-config.md` and `docs/model-config.zh.md` gain a section. Docs
  go in their own PR after the code PR.
- Additive: no migrating guide.

## 5. Left to the builder

- Whether the block keeps `model_preset` after expansion. A second expansion
  of an already expanded config must not fail as a mixed block.
- How a config built in code rather than loaded gets expanded: a public
  method the embedder calls, with the loaders as the documented path.
- Field order, error wording, test layout.
