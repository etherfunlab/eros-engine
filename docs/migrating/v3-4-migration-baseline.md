# Migrating to v3.4: the migration baseline

**Applies to:** operators upgrading an existing database, and code that
embeds the `eros-engine-store` crate and runs its migrations itself. Nothing
on the HTTP surface changes here.

The other notes for this release: [several messages answered by one reply](v3-4-async-burst-merge.md), [groups of 64](v3-4-groups-of-64.md), [internet cafes and card 1.7.6](v3-4-internet-cafe-and-card-1-7-6.md), [the time of day in pictures](v3-4-picture-time-of-day.md), [the withheld picture](v3-4-withheld-picture.md), [the old judge contract removed](v3-4-legacy-judge-removed.md).

**Design:** [`2026-12-27-v3-4-migration-baseline-design.md`](../superpowers/specs/2026-12-27-v3-4-migration-baseline-design.md)

The earlier baseline and migrations `0104` to `0109`, which together are the
schema of v3.3, v3.3.1 and v3.3.2, are folded into one `0000_baseline.sql`.
The release's own migrations, `0110` and `0111`, are separate files after it.
A fresh database installs from those files and needs nothing from you. The
first `migrate` on an existing database rewrites its `_sqlx_migrations`
bookkeeping (the rows at or under 109 become one baseline row); that rewrite
leaves the schema as it is.

## From v3.3, v3.3.1 or v3.3.2

Run `migrate`, then start the new image. `migrate` folds the history, then
applies the two migrations of this release:

- `0110` lets `engine.chat_turn_queue.status` be `merged` and adds
  `merged_into` ([a burst of async messages is answered once](v3-4-async-burst-merge.md#the-steps)).
- `0111` adds four nullable columns to `engine.user_metadata` for the
  [bio](../insights.md#the-bio), and an index.

Neither rewrites a row. The fold is bookkeeping only: no schema change,
metadata-speed, idempotent. It commits on its own, before `0110` runs. A
history that reached 0109 with a failed migration row at or under it is
refused with the version named; repair it first.

`serve` does not start on a config file that still sets `mode = "legacy"` on
`[tasks.pde_decision]`:
[the legacy judge contract is removed](v3-4-legacy-judge-removed.md). Change
the file before you swap the image.

## Older than v3.3

Not supported directly: the pending migrations below the baseline floor do not
exist as files, and `migrate` refuses, changing nothing:

```
this database predates v3.3 (its migration history stops before 0109); upgrade to v3.3.2 and run its migrations first (a database older than v3.2.1 goes through v3.2.2 on the way, one older than v3.1.4 through v3.1.5 before that, and one older than v2.3.1 through v2.3.1 before that)
```

The step to v3.3.2 drops tables and deletes rows, and wants a backup and every
older instance stopped: follow
[the upgrade, in order](v3-3-insight-3-0.md#the-upgrade-in-order). Read the
guide of each release on the way, then come back here.

## Embedders

Call the crate's entry, which is what the engine binary's `migrate`
subcommand runs:

```rust
eros_engine_store::migrate(&pool).await?;
```

`sqlx migrate run --source …` and a raw `sqlx::migrate!` against the crate's
`migrations/` directory do not work on an existing database that has not been
folded: sqlx refuses the history, and against a populated schema the
baseline's own guard aborts. A fresh database works either way.

## Rollback

The fold changes no schema and no data, and a v3.3 image runs on the schema
`0110` and `0111` leave. Start it without its `migrate` step: once the history
is folded, the `migrate` of a v3.3 image refuses the database and changes
nothing (it reads the folded history as one from before its own baseline, and
says the database predates v3.2.1). `serve` never reads the bookkeeping. On a
platform that runs `migrate` as a release step, override or skip that step.
Unfolding the history is not supported.

A v3.3 image does not know the queue status `merged`. When a client sends the
`client_msg_id` of a merged message again, v3.3 answers `already_queued` each
time, also after the reply is there. The message and its reply are in the
history as usual, so a client should read those and stop sending it.
