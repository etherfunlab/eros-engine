# Migrating to v3.1.0: goodwill and the water group

**Applies to:**
- deployments: one migration, run before the new image serves;
- clients that read the affinity snapshot, or that show together actions by group;
- anyone who queries `engine.companion_affinity`, `engine.companion_affinity_events` or `engine.companion_decision_events`;
- crate users who build `Affinity` or `AffinityRow` by hand, call `AffinityRepo::record_ghost`, or match on `ActionGroup`.

Every wire change is added: no field, route, frame or value is removed or renamed. Migration `0099` adds one column with a default. Two things are new. **Goodwill** is what she makes of the user as a person: a value per relationship, moved by the affinity judge's levels, that changes the odds of a few outcomes before the judge. **The water group** gathers four together actions under one label and changes nothing the engine decides.

**Design:** [`2026-12-13-water-group-and-goodwill-design.md`](../superpowers/specs/2026-12-13-water-group-and-goodwill-design.md)

The rules are in:
- [goodwill](../affinity-model.md#goodwill) (how it moves, the four rolls, where it is stored and served);
- [ghosting on goodwill](../ghost-mechanics.md#ghosting-on-goodwill) and [the ghost the engine imposes](../ghost-mechanics.md#ghosting-the-engine-imposes);
- [together-action groups](../life-events-needs.md#together-action-groups) and [what a refusal costs](../life-events-needs.md#what-a-refusal-costs);
- [the affinity snapshot](../api-reference.md#get-bffv1compaffinitysession_id).

## What changes on upgrade

Nothing at first. Every existing row starts at goodwill `0`, and at `0` no roll acts. Goodwill then moves on each judged turn and each settled date: up `0.01` when the judge reads warmth level 3, down `0.05` when it reads patience level 1, within `−1..=1`, with no decay. A deployment that runs no affinity evaluation never moves it.

Once a relationship's goodwill is away from `0`, four rolls run on its 1:1 chat turns, before the judge:

| Roll | When | Chance |
|---|---|---|
| accept an action | goodwill above 0; an action no rule refused and no taste roll decided; never `break_up` or `propose` | `0.3 × goodwill` |
| refuse an action | goodwill below 0; the same actions | `0.3 × (−goodwill)` |
| answer while offline | goodwill above 0; a text turn while her foreground event is offline | `0.5 × goodwill` |
| ghost | goodwill below 0; a text turn she owes no reply, outside a date, that the ghost protections allow | `0.3 × (−goodwill)` |

What users will notice, on a relationship whose goodwill has moved:

- **Actions.** A user she thinks well of has more of their actions accepted, one she thinks badly of more refused. The judge is told the outcome as it is told the taste roll's, never goodwill; a refusal costs what that refusal always costs.
- **Offline.** She sometimes answers a text message while she is offline (asleep, busy, out). The reply knows she is busy, and it may itself be a ghost.
- **Ghosts.** She sometimes leaves a text message unanswered without the judge. The turn is the usual three ghost frames. It counts as her ghost: `ghost_streak`, `total_ghosts` and `last_ghost_at` move, so the one-hour cooldown and the no-third-in-a-row rule apply after it, and the user's message carries a read receipt (`read_at`), as a judge's ghost does.

With `[tasks.pde_decision].ghosting = false` neither offline roll nor ghost roll runs; the action rolls still do.

Goodwill reaches no prompt, composer input or reply text. A custom judge prompt needs no change.

## Wire

| Where | Change |
|---|---|
| `AffinitySnapshot`: `GET /bff/v1/comp/affinity/{session_id}`, each item of `GET /bff/v1/comp/affinities/{user_id}`, the life-choice answer (its JSON response and its stream's `resolved` frame) and the date's end route | `goodwill`, a number in `−1..=1`, always present. Read-only. |
| `state_after` on `GET /bff/v1/comp/affinity/{session_id}/event` | `goodwill`, on events written by this version; absent on older rows. |

The water group has no wire field: no response carries an action's group. `swim_together`, `scuba_dive_together`, `surf_together` and `windsurf_together` are the water group; the swim was general and the other three thrill. A client that shows together actions by group takes the group from [the docs](../life-events-needs.md#together-action-groups). Nothing about the four changes: the same taste keys (`water` for the swim, `sea_activities` else `risky` for the other three), the same refusal costs (chemistry for the swim, bond for the other three), the same swimwear, period roll and `fkk`.

## Stored data

- `engine.companion_affinity.goodwill`, `double precision NOT NULL DEFAULT 0`, checked to `[-1, 1]`. No backfill: every existing row reads `0`.
- `engine.companion_affinity_events`: `state_before` and `state_after` carry `goodwill`. A `ghost` row of a goodwill ghost has `context` `{"cause": "goodwill"}`; every other `ghost` row keeps `{}`. The ghost the engine imposes while she is offline still writes no row.
- `engine.companion_decision_events.inputs` carries `goodwill`, and `goodwill_roll` (`accept`, `refuse` or `offline_reply`) when a roll acted on the turn. A goodwill ghost runs no judge and writes no decision row; its affinity event row is the record.

## Clients

1. **Goodwill.** Read `goodwill` off the snapshot if you want to show it. It moves slowly and only on judged turns.
2. **Groups.** If you show together actions by group, add the water group and move the four actions into it.

## Deployments

1. **Run `migrate`, then start the new image.** Migration `0099` adds one `NOT NULL` column with a constant default and a check; it is a catalog change, and it gives up after a three-second lock wait instead of blocking.
   - The previous image reads `engine.companion_affinity` with `SELECT *` and ignores a column it does not know, and its inserts take the default, so it keeps working against the migrated table.
   - The new image against the unmigrated table fails every affinity read, and with it every chat turn.
2. **A second deployment on the same database** starts its new image only after that `migrate`, for the same reason.
3. Nothing else to run: no config key.

### Rolling back

Redeploy the previous image and leave the column. Do not run the previous image's `migrate` step once `0099` is applied: it refuses a database with a migration it does not know. On the previous image:

- **No goodwill roll runs**, and goodwill no longer moves: the stored values stay as they are, and a later return to this version resumes from them.
- **The snapshot has no `goodwill`.**
- Rows written on this version keep their `goodwill` snapshot keys and ghost `cause`; nothing reads them.

## Crate users

In `eros-engine-core`:
- `goodwill` is a new module: `stepped` (the step), `action_roll`, `replies_offline` and `ghosts` (the rolls), and the constants `STEP_UP`, `STEP_DOWN`, `ACCEPT_SCALE`, `REFUSE_SCALE`, `OFFLINE_REPLY_SCALE` and `GHOST_SCALE`.
- `affinity::Affinity` gains `goodwill: f64` (`#[serde(default)]`). A caller that builds the struct field by field adds it.
- `events::ActionGroup` gains `Water`. `EventKind::together_group` returns it for `SwimmingTogether`, `ScubaDivingTogether`, `SurfingTogether` and `WindsurfingTogether`, and `UserAction::together_group` and `group` for the four actions that place them. A `match` on `ActionGroup` gains the arm.

In `eros-engine-store`:
- `affinity::AffinityRow` gains `goodwill`.
- `AffinityRepo::record_ghost` takes a third argument, `cause: Option<&str>`, written as the ghost row's `context.cause`; pass `None` for the row it wrote before.
- The affinity writes behind `persist_with_event` and a date's settlement step goodwill by the levels they are given.
