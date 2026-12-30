# Migrating to v3.5: the migration baseline

**Applies to:** operators upgrading an existing database, and code that
embeds the `eros-engine-store` crate and runs its migrations itself. Nothing
on the HTTP surface changes here.

The other notes for this release: [the event scriptwriter](v3-5-event-scriptwriter.md), [card 2.0 and phases](v3-5-card-2-0-phases.md).

**Design:** [`2026-12-30-v3-5-migration-baseline-design.md`](../superpowers/specs/2026-12-30-v3-5-migration-baseline-design.md)

The earlier baseline and migrations `0110` to `0112`, which together are the
schema of v3.4.2, are folded into one `0000_baseline.sql`. The release's own
migrations, `0113` and `0114`, are separate files after it. A fresh database
installs from those files and needs nothing from you. The first `migrate` on
an existing database rewrites its `_sqlx_migrations` bookkeeping (the rows at
or under 112 become one baseline row); that rewrite leaves the schema as it
is.

## From v3.4.2

Run `migrate`, then start the new image. `migrate` folds the history, then
applies the two migrations of this release:

- `0113` creates the two tables of the
  [event scriptwriter](v3-5-event-scriptwriter.md). Archiving a relationship
  and erasing a user need them, whether or not the scriptwriter is on.
- `0114` adds one nullable column, `engine.persona_genomes.phases`
  ([card 2.0 and phases](v3-5-card-2-0-phases.md#the-order-to-deploy-in)).

Neither rewrites a row. The fold is bookkeeping only: no schema change,
metadata-speed, idempotent. It commits on its own, before `0113` runs. A
history that reached 0112 with a failed migration row at or under it is
refused with the version named; repair it first.

## From v3.4 or v3.4.1

Their history stops at `0111`. Upgrade to v3.4.2 and run its `migrate`
first: it applies `0112`, which adds one nullable column and a check to
`engine.life_choices` and rewrites no row. Then come back here.

## Older than v3.4

Not supported directly: the pending migrations below the baseline floor do not
exist as files, and `migrate` refuses, changing nothing:

```
this database predates v3.4.2 (its migration history stops before 0112); upgrade to v3.4.2 and run its migrations first (a database older than v3.3 goes through v3.3.2 on the way, one older than v3.2.1 through v3.2.2 before that, one older than v3.1.4 through v3.1.5 before that, and one older than v2.3.1 through v2.3.1 before that)
```

A v3.3 database upgrades to v3.4.2 directly
([the v3.4 baseline](v3-4-migration-baseline.md)). The step to v3.3.2 drops
tables and deletes rows, and wants a backup and every older instance stopped:
follow [the upgrade, in order](v3-3-insight-3-0.md#the-upgrade-in-order). Read
the guide of each release on the way, then come back here.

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

The fold changes no schema and no data, and a v3.4.2 image runs on the schema
`0113` and `0114` leave. Start it without its `migrate` step: once the history
is folded, the `migrate` of a v3.4 image refuses the database and changes
nothing (it reads the folded history as one from before its own baseline, and
says the database predates v3.3). `serve` never reads the bookkeeping. On a
platform that runs `migrate` as a release step, override or skip that step.
Unfolding the history is not supported.

A v3.4.2 image knows neither a card's phases nor `spec_version` `"2.0"`
([what that means for cards already sent](v3-5-card-2-0-phases.md#the-order-to-deploy-in)).
