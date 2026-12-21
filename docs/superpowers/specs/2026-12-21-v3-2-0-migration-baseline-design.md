# The v3.2.0 migration baseline — Design

- **Date:** 2026-12-21
- **Status:** Approved
- **Type:** Store change for v3.2.0: the baseline and migrations 0078–0100
  are folded into a new baseline file, and the `migrate` entry's collapse
  step moves its floor from 0077 to 0100. No schema change and no HTTP
  surface change.
- **Owner:** enriquephl (sole dev)
- **Target:** `eros-engine` — `crates/eros-engine-store/migrations/`,
  `crates/eros-engine-store/src/migrate.rs`, `docs/deploying*.md`,
  `docs/migrating/`, the docs that point at migration files.
- **Builds on:** `2026-10-27-migration-baseline-squash-design.md` (the v2.5.0
  baseline). That design's mechanism is kept whole; this one moves its floor
  and says how the move is repeated at each later minor release.

## 1. Motivation

*(owner's ruling)* v3.2.0 is a baseline: a new deployment installs it from
nothing. And from here on every minor release (3.3.0, 3.4.0, …) is one.

The v2.5.0 baseline holds the v2.3.1 schema. Twenty-four migrations have
piled on top of it since (0078–0101), so a fresh database, and every test
database, again replays a history that only matters to databases that lived
through it: the Insights 2.0 backfill over rows that do not exist, columns
added one release and constrained the next.

The upgrade path must not regress for a deployment on the latest release.

## 2. Decisions

1. **The floor is 0100, the schema of v3.1.4 and v3.1.5.** `0000_baseline.sql`
   and `0078_…` through `0100_user_metadata.sql` are deleted and replaced by
   one new `0000_baseline.sql`, version 0, whose result on an empty database
   is exactly what the old baseline plus 0078–0100 produce: the schema, and
   the one constant seed the chain carries (the
   `engine.error_handling_config` row of ten fallback phrases).
2. **`0101_napping.sql` stays an incremental file.** It is v3.2.0's own
   migration: a database on v3.1.5 has not run it, and running it is what
   upgrading means. On a fresh database it updates no row. The rule this
   sets for every later baseline: **the floor is the last migration of the
   release before, and the new release's own migrations stay as files.**
3. **A database upgrades directly from v3.1.4 or v3.1.5.** Its history
   (the old baseline row and rows 78–100) is collapsed onto the new baseline
   row, then 0101 runs. A database whose history stops before 0100 is
   refused, as a pre-v2.3.1 one is today, with the instruction to upgrade to
   v3.1.5 and run its migrations first. That holds for a database still on
   the pre-v2.5.0 chain as well: same refusal, same instruction.
4. **The mechanism is unchanged.** `eros_engine_store::migrate` stays the
   only supported entry; the collapse stays one transaction under the
   advisory lock; sqlx's validation stays on; the baseline file keeps its
   guard against being run on an existing database. Only the floor and the
   words of the refusal change.
5. **v3.2.0 is the release vehicle,** together with need system 2.0 and
   sleep. The guide for this change is its own file beside theirs.

## 3. The baseline file

`crates/eros-engine-store/migrations/0000_baseline.sql`, replaced:

- **Header:** what it is, the floor (v3.1.5 / 0100), that existing databases
  never run it, and that it is frozen once released.
- **Guard:** the same `DO` block, raising when `engine.chat_messages`
  exists.
- **Body:** the complete schema as of 0100, from a schema-only dump; the
  role-guarded lockdown block the current baseline ends with (it walks every
  table of `engine`, so it covers the tables added since); row-level
  security on `_sqlx_migrations`; the `error_handling_config` row.
- **Not in the body:** `_sqlx_migrations`, dump noise, and every
  data-touching step of 0078–0100 (the Insights 2.0 backfill and the like:
  no-ops on an empty database).

**Generation procedure** (repeated at each minor release, documented in the
PR, not shipped as a script):

1. On the commit before the squash, run `eros-engine migrate` against an
   empty scratch database, stopping at the floor (drop the files above it
   from a scratch copy of the directory).
2. `pg_dump --schema-only --no-owner --no-privileges`, strip the
   `_sqlx_migrations` table and the `SET` noise, append the lockdown block
   and the seed, prepend the header and the guard.
3. **Parity check, before the PR opens:** the schema-only dump of (new
   baseline on an empty database) equals the dump of (old chain through the
   floor on an empty database), and so does a data dump of
   `engine.error_handling_config`. Both diffs are empty.

The ongoing guarantee is the store and server suites, which build every test
database from the new baseline plus 0101.

## 4. The collapse step

`crates/eros-engine-store/src/migrate.rs`:

- `FLOOR` becomes `100`.
- The cases are the ones the v2.5.0 design lists, read against the new
  floor:
  - no `_sqlx_migrations` → fresh → nothing to do;
  - no row at or under the floor → nothing to fold;
  - exactly one row at or under the floor, row 0 with the embedded
    baseline's checksum → already collapsed;
  - row 100 applied → delete rows 0–100, insert the baseline row;
  - anything else → `PredatesBaseline`.
- `PredatesBaseline` reads: *this database predates v3.1.4 (its migration
  history stops before 0100); upgrade to v3.1.5 and run its migrations
  first.*
- A failed row at or under the floor is still `DirtyHistory`.

A database collapsed by v2.5.0–v3.1.5 holds row 0 with the *old* baseline's
checksum and rows 78–100: more than one row under the floor, so it is folded
again. A database that stopped at any earlier release lacks row 100 and is
refused.

## 5. Tests

`migrate.rs`'s own tests, rewritten against the new floor:

- **Fresh:** the applied versions are `[0, 101]`.
- **Upgrade from v3.1.5, end to end:** a bare database on which the test
  executes the baseline body (it is the v3.1.5 schema), stubs
  `_sqlx_migrations` with row 0 under a foreign checksum and rows 78–100,
  seeds one `asleep` event row, and runs `migrate`: rows 1–100 are gone, row
  0 carries the embedded checksum, 0101 is applied and the event row reads
  `napping`.
- **Refusals, untouched:** a history that stops at 0099 (v3.1.3); a
  v2.5.0-collapsed history that stops at 0081; a pre-v2.3.1 history; a
  failed row under the floor.
- **Idempotence:** a second `migrate` changes nothing.
- **Guard:** the baseline executed against a migrated database raises.
- The foreign-key-index test and the no-schema-pinned-vector test keep
  running against the new baseline.

The test of 0101 (`the_asleep_kind_is_renamed_napping`) keeps building its
database from the migrations below 101, which is now the baseline alone.

No other test in the workspace replays part of the history.

## 6. Documentation

- `docs/migrating/v3-2-0-migration-baseline.md` (English):
  - **v3.1.4 or v3.1.5 → v3.2.0:** the normal image swap and `migrate`; the
    collapse rewrites bookkeeping only, then 0101 runs.
  - **Anything older:** upgrade to v3.1.5 first, reading each release's
    guide on the way; `migrate` refuses otherwise.
  - Raw `sqlx migrate run` stays unsupported against an existing database.
  - **Rolling back** to v3.1.5: start the old image without its `migrate`
    step. On a collapsed database the old `migrate` refuses before
    changing anything (it finds one row under its own floor of 77 with a
    checksum that is not its baseline's and no row 77, which it reads as a
    pre-v2.3.1 history); `serve` never reads the bookkeeping. On Fly
    that means overriding the release command for the rollback deploy.
  - **Shared databases:** when several apps run against one database, the
    first v3.2.0 `migrate` collapses it for all of them, and from then on
    an older image cannot deploy through its normal release command on any
    of them. Upgrade them together.
- The need-system guide (`v3-2-0-need-system-2-0-and-sleep.md`) links to it
  from its deployment section.
- `docs/deploying*.md`: the upgrade note names the new floor.
- Docs that point at a deleted migration file (`insights*.md`,
  `memory-layers*.md`, `activities*.md`, `affinity-model*.md`) point at
  `0000_baseline.sql`.

## 7. Out of scope

- Any schema change: the end state of every path is what it is today.
- `0101`: it is not folded (§2.2).
- The release itself (version bump, tag, crates): the standard flow.

## 8. Author's calls *(may be overturned)*

- The floor (§2.1). A lower floor would let a database jump from an older
  release in one deploy, at the price of keeping that many incremental
  files for every fresh install; v2.5.0 took that price for one release
  whose upgrade was a two-step. Nothing since v3.1.4 is one.
- The procedure stays a documented sequence of commands, not a script in
  the repository: it runs once per minor release and needs a judgement on
  what the dump has lost each time.

## 9. Left to the builder

- Repointing the doc references (§6).
- The dump's internal order and the dollar-quoting tags.
- The dummy checksums of the fabricated v3.1.5 history.
