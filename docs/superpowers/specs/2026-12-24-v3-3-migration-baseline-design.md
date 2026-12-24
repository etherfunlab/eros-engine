# The v3.3 Migration Baseline — Design

- **Date:** 2026-12-24
- **Status:** Approved by the owner, 2026-12-24. Ships in v3.3.
- **Type:** Store change for v3.3: the baseline and migrations 0101–0103 are
  folded into a new baseline file, and the `migrate` entry's collapse step
  moves its floor from 0100 to 0103. No schema change and no HTTP surface
  change of its own.
- **Owner:** enriquephl (sole dev)
- **Target:** `crates/eros-engine-store/migrations/`,
  `crates/eros-engine-store/src/migrate.rs`, `docs/deploying*.md`,
  `docs/migrating/`, the docs that point at migration files.
- **Builds on:** `2026-12-21-v3-2-0-migration-baseline-design.md`. Its
  mechanism, its generation procedure and its parity check are used
  unchanged; this design only states the new floor.

## 1. Decisions

1. *(owner's standing ruling)* Every minor release is a baseline a new
   deployment installs from nothing.
2. **The floor is 0103, the schema of v3.2.1 and v3.2.2.**
   `0000_baseline.sql` and `0101_napping.sql` through
   `0103_persona_relations.sql` are replaced by one new `0000_baseline.sql`
   whose result on an empty database is exactly theirs, with the one seed
   row the chain carries.
3. **v3.3's own migrations stay incremental files:** `0104` (generation
   timing), `0105` (memory layers), `0106` (views), `0107` (retirement), `0108`
   (`0108_views_presses_after.sql`), `0109` (`0109_drop_insights_snapshot.sql`).
   A fresh database therefore creates the tables `0107` and `0109` drop and
   then drops them. That is the rule the v3.2.0 design set, and it keeps the upgrade
   path and the fresh path on the same files.
4. **A database upgrades directly from v3.2.1 or v3.2.2.** Its history is
   collapsed onto the new baseline row, then 0104–0109 run. A database whose
   history stops before 0103 is refused with the instruction to upgrade to
   v3.2.2 and run its migrations first.
5. The data-touching statements of 0101–0103 are not carried into the
   baseline; they are no-ops on an empty database.

## 2. The collapse step

`migrate.rs`: `FLOOR` becomes `103`. The cases are the v3.2.0 design's, read
against the new floor. `PredatesBaseline` reads: *this database predates
v3.2.1 (its migration history stops before 0103); upgrade to v3.2.2 and run
its migrations first.*

## 3. Tests

`migrate.rs`'s tests, rewritten against the new floor as the v3.2.0 design
rewrote them:

- Fresh: the applied versions are `[0, 104, 105, 106, 107, 108, 109]`.
- Upgrade from v3.2.2, end to end: the baseline body executed on a bare
  database, `_sqlx_migrations` stubbed with row 0 under a foreign checksum
  and rows 101–103, then `migrate`: rows 1–103 are gone, row 0 carries the
  embedded checksum, 0104–0109 are applied.
- Refusals, untouched: a history that stops at 0102; a history collapsed by
  v3.2.0 that stops at 0101; a pre-v3.1.4 history; a failed row under the
  floor.
- Idempotence, the guard, the foreign-key-index test and the
  no-schema-pinned-vector test keep running against the new baseline.
- The tests of 0104–0109 build their database from the baseline and the files
  below the one they test.

## 4. Rollout

One pull request, after every migration of the release has merged and before
the release pull request. The parity check of the v3.2.0 design (two empty
diffs) is run before it opens and reported in it.

`docs/migrating/v3-3-migration-baseline.md`: v3.2.1 or v3.2.2 upgrades with
the normal image swap and `migrate`; anything older goes to v3.2.2 first; a
fresh install needs nothing. `docs/deploying*.md` and any doc that names a
folded migration file are updated in the same pull request.
