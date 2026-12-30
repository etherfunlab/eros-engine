# The v3.5 Migration Baseline — Design

- **Date:** 2026-12-30
- **Status:** Approved by the owner's standing ruling that every minor release
  is a baseline. Ships in v3.5.
- **Type:** Store change for v3.5: the baseline and migrations 0110–0112 are
  folded into a new baseline file, and the `migrate` entry's collapse step
  moves its floor from 0109 to 0112. No schema change and no HTTP surface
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
2. **The floor is 0112, the schema of v3.4.2.** `0000_baseline.sql`,
   `0110_chat_turn_merge.sql`, `0111_user_bio.sql` and
   `0112_life_choice_variant.sql` are replaced by one new `0000_baseline.sql`
   whose result on an empty database is exactly theirs, with the one seed row
   the chain carries.
3. **v3.5's own migrations stay incremental files:** `0113`
   (`0113_event_scripts.sql`) and `0114` (`0114_persona_genome_phases.sql`).
4. **A database upgrades directly from v3.4.2.** Its history is collapsed
   onto the new baseline row, then 0113 and 0114 run. A database whose
   history stops before 0112 is refused with the instruction to upgrade to
   v3.4.2 and run its migrations first: one on v3.4 or v3.4.1 stops at 0111
   and takes that step, which adds one nullable column and a check.
5. None of 0110–0112 touches a row, so nothing data-touching is left out of
   the baseline.

## 2. The collapse step

`migrate.rs`: `FLOOR` becomes `112`. The cases are the v3.2.0 design's, read
against the new floor. `PredatesBaseline` reads: *this database predates
v3.4.2 (its migration history stops before 0112); upgrade to v3.4.2 and run
its migrations first*, followed by the releases an older database goes
through on the way.

## 3. Tests

`migrate.rs`'s tests, against the new floor:

- Fresh: the applied versions are `[0, 113, 114]`.
- Upgrade from v3.4.2, end to end: the baseline body executed on a bare
  database, `_sqlx_migrations` stubbed with row 0 under a foreign checksum
  and rows 110–112, then `migrate`: rows 1–112 are gone, row 0 carries the
  embedded checksum, 0113 and 0114 are applied, and a genome row that was
  there is still there, without phases.
- Refusals, untouched: a history that stops at 0111 (v3.4, v3.4.1); a v3.3.2
  history; a v3.2.2 history; a v3.1.5 history; one from before the first
  baseline; a failed row under the floor.
- Idempotence, the guard, the foreign-key-index test and the
  no-schema-pinned-vector test keep running against the new baseline.

## 4. Rollout

One pull request, after every migration of the release has merged and before
the release pull request. The parity check of the v3.2.0 design (two empty
diffs) is run before it opens and reported in it.

`docs/migrating/v3-5-migration-baseline.md`: v3.4.2 upgrades with the normal
image swap and `migrate`; anything older goes to v3.4.2 first; a fresh
install needs nothing. `docs/deploying*.md` and any doc that names a folded
migration file are updated in the same pull request.
