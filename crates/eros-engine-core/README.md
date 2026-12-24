# eros-engine-core

[![Crates.io](https://img.shields.io/crates/v/eros-engine-core.svg)](https://crates.io/crates/eros-engine-core)
[![Docs.rs](https://docs.rs/eros-engine-core/badge.svg)](https://docs.rs/eros-engine-core)
[![License: AGPL v3](https://img.shields.io/badge/License-AGPL_v3-blue.svg)](https://www.gnu.org/licenses/agpl-3.0)

Pure-domain types and rules for the [`eros-engine`](https://github.com/etherfunlab/eros-engine) AI companion engine. No I/O, no async, no database — just data structures and the logic that operates on them.

## What's in here

- `persona` — persona definitions and instance state.
- `affinity` — the six-dimensional relationship vector with its graded write pipeline and decay rules.
- `pde` — the Persona Decision Engine: rules that decide *how* a persona responds before the LLM call.
- `ghost` — the silence score, and whether a turn qualifies for the persona to go silent on it.
- `group` — group chat's pure half: the director's output, how it becomes an ordered cast, and how a transcript line reads to one speaker.
- `needs` — the persona's four basic needs, how they carry forward in time, and how an accepted give moves them.
- `events` — life event categories and kinds, and the two-stage draw that picks one.
- `views` — the vocabulary of views, the level read from a view's evidence, and the checks on a reader's operations.
- `memory_domain` — the domains a memory about the user is labelled with, and what each decides.
- `types` — shared IDs, timestamps, and enums.

## Use it

```toml
[dependencies]
eros-engine-core = "3.2"
```

This crate is the foundation for the rest of the workspace:

- [`eros-engine-store`](https://crates.io/crates/eros-engine-store) — Postgres + pgvector persistence
- [`eros-engine-llm`](https://crates.io/crates/eros-engine-llm) — OpenRouter / Voyage HTTP clients

## License

AGPL-3.0-only. See [LICENSE](https://github.com/etherfunlab/eros-engine/blob/main/LICENSE).
