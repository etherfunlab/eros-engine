# The v3.4 Migration Baseline — Design

- **Date:** 2026-12-27
- **Status:** Approved by the owner's standing ruling that every minor release
  is a baseline. Ships in v3.4.
- **Type:** Store change for v3.4: the baseline and migrations 0104–0109 are
  folded into a new baseline file, and the `migrate` entry's collapse step
  moves its floor from 0103 to 0109. No schema change and no HTTP surface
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
2. **The floor is 0109, the schema of v3.3, v3.3.1 and v3.3.2.**
   `0000_baseline.sql` and `0104_generation_timing.sql` through
   `0109_drop_insights_snapshot.sql` are replaced by one new
   `0000_baseline.sql` whose result on an empty database is exactly theirs,
   with the one seed row the chain carries. The tables `0107` and `0109`
   drop are therefore not in it at all.
3. **v3.4's own migrations stay incremental files:** `0110`
   (`0110_chat_turn_merge.sql`) and `0111` (`0111_user_bio.sql`).
4. **A database upgrades directly from any v3.3 release.** Its history is
   collapsed onto the new baseline row, then 0110 and 0111 run. A database
   whose history stops before 0109 is refused with the instruction to upgrade
   to v3.3.2 and run its migrations first.
5. The data-touching statements of 0104–0109 (the moves and deletions of
   0105, the marks of 0106, the tombstones 0107 removes) are not carried into
   the baseline; they are no-ops on an empty database.

## 2. The collapse step

`migrate.rs`: `FLOOR` becomes `109`. The cases are the v3.2.0 design's, read
against the new floor. `PredatesBaseline` reads: *this database predates v3.3
(its migration history stops before 0109); upgrade to v3.3.2 and run its
migrations first*, followed by the releases an older database goes through on
the way.

## 3. Tests

`migrate.rs`'s tests, against the new floor:

- Fresh: the applied versions are `[0, 110, 111]`.
- Upgrade from v3.3.2, end to end: the baseline body executed on a bare
  database, `_sqlx_migrations` stubbed with row 0 under a foreign checksum
  and rows 104–109, then `migrate`: rows 1–109 are gone, row 0 carries the
  embedded checksum, 0110 and 0111 are applied.
- Refusals, untouched: a history that stops at 0108; a v3.2.2 history; a
  v3.1.5 history; one from before the first baseline; a failed row under the
  floor.
- Idempotence, the guard, the foreign-key-index test and the
  no-schema-pinned-vector test keep running against the new baseline.
- The tests of 0105–0109 go with the files they test.

## 4. Rollout

One pull request, after every migration of the release has merged and before
the release pull request. The parity check of the v3.2.0 design (two empty
diffs) is run before it opens and reported in it.

`docs/migrating/v3-4-migration-baseline.md`: any v3.3 release upgrades with
the normal image swap and `migrate`; anything older goes to v3.3.2 first; a
fresh install needs nothing. `docs/deploying*.md` and any doc that names a
folded migration file are updated in the same pull request.
