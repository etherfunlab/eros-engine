# Migrating to v3.3: the migration baseline

**Applies to:** operators upgrading an existing database, and code that
embeds the `eros-engine-store` crate and runs its migrations itself. Nothing
on the HTTP surface changes here. The other notes for this release:
[views, and the end of the fact ledger and the profiles](v3-3-insight-3-0.md),
[shared and private memory](v3-3-memory-3-0.md),
[the judge, the reply's history, chat styles, and running with reasoning on](v3-3-pde-2-0.md),
[affinity, judged over several turns](v3-3-affinity-5-2.md).
**Design:** [`2026-12-24-v3-3-migration-baseline-design.md`](../superpowers/specs/2026-12-24-v3-3-migration-baseline-design.md)

The earlier baseline and migrations `0101–0103`, which together are the schema
of v3.2.1 and v3.2.2, are folded into one `0000_baseline.sql`. The release's
own migrations, `0104` to `0109`, are separate files after it. A fresh
database installs from those files and needs nothing from you. The first
`migrate` on an existing database rewrites its `_sqlx_migrations` bookkeeping
(the rows at or under 103 become one baseline row); that rewrite leaves the
schema as it is.

## From v3.2.1 or v3.2.2

Swap images and run `migrate`, in the order of
[the upgrade, in order](v3-3-insight-3-0.md#the-upgrade-in-order): every v3.2
instance stops and a backup is made before `migrate` runs. `migrate` folds the
history, then applies `0104` to `0109`. What those change is in the three
guides above.

The fold is bookkeeping only: no schema change, metadata-speed, idempotent. It
commits on its own, before `0104` runs. A history with a failed migration row
at or under 103 is refused with the version named; repair it first.

## Older than v3.2.1

Not supported directly: the pending migrations below the baseline floor do not
exist as files, and `migrate` refuses, changing nothing:

```
this database predates v3.2.1 (its migration history stops before 0103); upgrade to v3.2.2 and run its migrations first (a database older than v3.1.4 goes through v3.1.5 on the way, and one older than v2.3.1 through v2.3.1 before that)
```

This includes a database on v3.2.0. Upgrade to v3.2.2 and run its migrations,
reading the guide of each release on the way, then come back here.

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

The fold changes no schema and no data. The release's migrations do, and
`0107` and `0109` drop tables: what the way back to v3.2 takes is in
[rolling back](v3-3-insight-3-0.md#rolling-back).

Once the history is folded, the `migrate` of a v3.2 image refuses the database
and changes nothing: it reads the folded history as one from before its own
baseline, and says the database predates v3.1.4. `serve` never reads the
bookkeeping. Where v3.2 can be started again on a folded database, start it
without its `migrate` step; on a platform that runs `migrate` as a release
step, override or skip that step. Unfolding the history is not supported.
