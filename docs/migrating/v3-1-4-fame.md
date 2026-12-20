# Migrating to v3.1.4: fame

**Applies to:**
- deployments: one migration, run before the new image serves;
- clients that read the two affinity reads, or the erase report;
- anyone who queries `engine.companion_decision_events`, or keeps a list of the tables an erasure touches;
- crate users who call `goodwill::action_roll` or `ChatRepo::set_action_response`, or build `activity::NewActivity`.

Every wire change is added: no field, route, frame or value is removed or renamed. Migration `0100` adds one table. **Fame** is new: how the user's actions are received, one value per user shared by every persona they talk to, moved by the answers their actions get, and read beside goodwill by the roll before the judge on an action.

The other notes for this release are [the steward's answer in the reply](v3-1-4-the-stewards-answer-in-the-reply.md).

**Design:** [`2026-12-19-fame-design.md`](../superpowers/specs/2026-12-19-fame-design.md)

The rules are in:
- [fame](../affinity-model.md#fame) (how it moves, the roll it joins, where it is stored and served);
- [the user_metadata table](../affinity-model.md#the-user_metadata-table);
- [what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes) and [what a refusal costs](../life-events-needs.md#what-a-refusal-costs);
- [the affinity read](../api-reference.md#get-bffv1compaffinitysession_id) and [the erase route](../api-reference.md#post-svcv1usersuser_iderase).

## What changes on upgrade

Nothing at first. Every user starts at fame `0`, and at fame `0` the roll before the judge is the goodwill roll it was. Fame then moves each time the answer to one of the user's actions is stored: down `0.01` on any refusal, whoever refused; up `0.01`, `0.02` or `0.03` on an accept, by the action ([the tiers](../affinity-model.md#how-fame-moves)); `0.01` for any accepted `sex_together` and any accepted lifted turn; nothing for `tip` and `break_up`. It stays within `−1..=1` and does not decay. A re-driven turn that stores the same answer moves nothing.

Once a user's fame is away from `0`, it changes one roll on their 1:1 action turns, before the judge: on an action no rule refused and no taste roll decided, that is neither lifted nor a `sex_together`, the roll reads `net = 0.3 × goodwill + 0.3 × fame`, accepting with a chance of `net` when it is positive and refusing with a chance of `|net|` when it is negative ([what fame changes](../affinity-model.md#what-fame-changes)). Lifted turns and every `sex_together` keep goodwill's roll and do not read fame; `break_up` and `propose` stay with the judge.

What users will notice: a user whose actions are mostly accepted has more of them accepted outright, with every persona, and one who is mostly refused more of them refused. A refusal costs what it always cost on the bond and chemistry lines. The judge is told the outcome, never fame.

Fame reaches no prompt, composer input or reply text. A custom judge prompt needs no change.

## Wire

| Where | Change |
|---|---|
| `GET /bff/v1/comp/affinity/{session_id}` | top-level `fame`, a number in `−1..=1`, beside `session_id`; always present, `affinity: null` included. Read-only. |
| `GET /bff/v1/comp/affinities/{user_id}` | top-level `fame`, beside `user_id`, the same value on every page. |
| `POST /svc/v1/users/{user_id}/erase` | `deleted` gains the key `user_metadata`. |

`AffinitySnapshot` does not change: `fame` is not inside `affinity`, and the life-choice answer, its `resolved` frame and the date's end route carry no `fame`. No stream frame changes.

## Stored data

- `engine.user_metadata`: `user_id uuid PRIMARY KEY` (no foreign key), `fame double precision NOT NULL DEFAULT 0` checked to `[-1, 1]`, `updated_at`. A user with no row reads fame `0`; the first answer that moves fame creates the row. No backfill: answers stored before the upgrade are not counted.
- `engine.companion_decision_events.inputs` carries `fame` on a turn that carries an action: the value read at the start of the turn. It is absent on any other turn. `goodwill_roll` reports the roll goodwill and fame share.
- An erasure deletes the user's `engine.user_metadata` row, and no row is written for an erased user.

## Clients

1. **Fame.** Read `fame` off either affinity read if you want to show it. It is the user's, not the relationship's: the same value on every session of theirs.
2. **Erase report.** A client that checks the `deleted` keys adds `user_metadata`.

## Deployments

1. **Run `migrate`, then start the new image.** Migration `0100` creates one table; an older image never names it, so the previous image keeps working against the migrated database.
   The new image against the unmigrated database:
   - fails both affinity reads;
   - fails the whole answer transaction of every action but `tip` and `break_up`: the stored answer, the event an accepted together action places, the status change of an accepted `propose`, a gift's item and the journal moment are all lost, and an accepted `date` does not open. The turn is still answered and the failure is logged;
   - fails the erase route after it has committed its tombstone. A repeat call once the table exists completes the erasure;
   - reads fame as `0` on every action turn, as its read fails open.
2. **A second deployment on the same database** starts its new image only after that `migrate`, for the same reason.
3. Nothing else to run: no config key.

### Rolling back

Redeploy the previous image and leave the table. Do not run the previous image's `migrate` step once `0100` is applied: it refuses a database with a migration it does not know. On the previous image:

- **No roll reads fame**, and fame no longer moves: the stored values stay as they are, and a later return to this version resumes from them. Answers stored meanwhile are never counted.
- **The affinity reads have no `fame`.**
- **An erasure does not delete the user's `engine.user_metadata` row.** Repeat the erase of every user erased during the rollback once the new image is back.

## Crate users

In `eros-engine-core`:
- `fame` is a new module: `accept_value` (what an accept of an action adds, `None` for `tip` and `break_up`), `moved` (the move from the answer a row held to the one now stored), `in_roll` (whether the roll reads fame), and the constants `REFUSE_VALUE`, `ACCEPT_TIER_1`, `ACCEPT_TIER_2`, `ACCEPT_TIER_3` and `SCALE`.
- `goodwill::action_roll` takes a fourth argument, `fame: f64`, before `roll`. Pass `0.0` for the roll it made before.

In `eros-engine-store`:
- `user_metadata` is a new module: `UserMetadataRepo { pool }` with `fame(user_id)`, `0` for a user with no row.
- `ChatRepo::set_action_response` takes a last argument, `fame_accept: Option<f64>`: what an accept of this action adds (`fame::accept_value`), or `None` to move nothing. With `Some`, the write moves the user's fame in its transaction.
- `activity::NewActivity` gains `fame_accept: Option<f64>`, read the same way by `ActivityRepo::accept`.
- `erase_user`'s report counts `user_metadata` in `deleted`.
