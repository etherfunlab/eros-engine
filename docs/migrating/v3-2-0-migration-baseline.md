# Migrating to v3.2.0: the migration baseline

**Applies to:** operators upgrading an existing database, and code that
embeds the `eros-engine-store` crate and runs its migrations itself. Nothing
on the HTTP surface changes here. The other notes for this release:
[her needs, her sleep and card 1.7.4](v3-2-0-need-system-2-0-and-sleep.md),
[the profile rebuild, button-only turns and together actions on a vehicle](v3-2-0-profile-rebuild-and-button-only-turns.md).
**Design:** [`2026-12-21-v3-2-0-migration-baseline-design.md`](../superpowers/specs/2026-12-21-v3-2-0-migration-baseline-design.md)

The v2.5.0 baseline and migrations `0078–0100`, which together are the
schema of v3.1.4 and v3.1.5, are folded into one `0000_baseline.sql`. A fresh
database installs from that file and the one migration after it, `0101`. The
first `migrate` on an existing database rewrites its `_sqlx_migrations`
bookkeeping (the rows at or under 100 become one baseline row); the schema
itself is untouched by that rewrite.

From here on every minor release is a baseline of this kind: it folds
everything up to the last migration of the release before it.

## From v3.1.4 or v3.1.5

Swap images and run `migrate` as usual. It folds the history, then applies
`0101`. The fold is bookkeeping only: no schema change, metadata-speed,
idempotent. A history that carries a failed migration row is refused with
the version named; repair it first.

## Older than v3.1.4

Not supported directly: the pending migrations below the baseline floor no
longer exist as files, and `migrate` refuses, changing nothing ("this
database predates v3.1.4"). Upgrade to v3.1.5 and run its migrations, reading
the guide of each release on the way, then come back here. A database older
than v2.3.1 goes through v2.3.1 first: v3.1.5 refuses it in the same way.

## Embedders

Call the crate's entry, which is what the engine binary's `migrate`
subcommand runs:

```rust
eros_engine_store::migrate(&pool).await?;
```

`sqlx migrate run --source …` and a raw `sqlx::migrate!` against the crate's
`migrations/` directory do not work on an existing database: sqlx reports
the folded versions as missing, and against a populated schema the
baseline's own guard aborts. A fresh database works either way.

## Rollback

- **To v3.1.5:** start the rolled-back image without its `migrate` step. On
  a folded database the old `migrate` refuses and changes nothing: it reads
  the folded history as one from before its own baseline, and says the
  database predates v2.3.1. `serve` never reads the bookkeeping. On a platform that
  runs `migrate` as a release step (Fly's `release_command`), override or
  skip that step for the rollback deploy. What the rolled-back image then
  meets in the data is in
  [the other guide](v3-2-0-need-system-2-0-and-sleep.md#rolling-back).
- **A database shared by several apps** (a staging and a production app):
  the first deploy of this release folds the bookkeeping for all of them,
  and from that moment an older image can no longer deploy through its
  normal release command on any of them. Upgrade them together.
- The fold loses nothing: it rewrites bookkeeping rows, not schema or data.
  Unfolding for an old image's `migrate` is not supported; roll forward.
