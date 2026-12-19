# Fame — Design

- **Date:** 2026-12-19
- **Status:** Approved
- **Type:** Engine change. One migration (`0100`, a new table). Additive wire
  change: `fame` on the two affinity reads (§7). Behaviour change: the roll
  before the judge on an action turn reads fame beside goodwill (§5). No
  prompt change, no card version.
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-12-13-water-group-and-goodwill-design.md` §5.1 (the
  goodwill roll on an action),
  `2026-12-19-goodwill-and-bond-lifts-on-fkk-and-unprotected-sex-design.md`
  (the lifted turns), `2026-10-05-chat-user-actions-design.md` (the stored
  answer of an action).

## 1. Intent

v3.1.3 made two asks easier through goodwill and the bond: an action done
with `fkk`, and sex without protection. Fame is the balance to those lifts
*(owner's statement)*. It is one value per user, shared by every persona
that user talks to, where goodwill is one value per relationship. It rises
when the user's actions are accepted and falls when they are refused. A
user of high fame has every action accepted more readily, except the ones
v3.1.3 already lifts and `sex_together`: those take nothing from fame, and
still cost fame when refused. *(Owner's rulings: per user, the two
directions, the exception.)*

**Goals.** A stored fame per user in −1..=1; moved by the answer each action
gets; read by the roll before the judge on every action turn outside the
exception.

**Non-goals.** A fame judge; decay or reset; fame in group chat, voice,
proactive messages or her own asks; any change to the taste roll, to what a
refusal costs on the bond and chemistry lines, or to the lifted turns of
v3.1.3.

**Anti-goals.** Fame in any prompt, composer input or reply text. Fame
adding to the accept of a lifted turn or of a `sex_together`. A second
stored copy of fame anywhere.

## 2. Today

On an action turn (`stream.rs`, the `taste_roll` site): rule-outs, then the
taste roll, then the goodwill roll (`goodwill::action_roll`), then the
judge. The goodwill roll runs only when no rule refused and the taste roll
left the turn to the judge. The answer in effect is stored on the user's
row as `metadata.action.response`, once the turn takes effect, at one of
two sites: `ChatRepo::set_action_response` (`store_action_response` in
`stream.rs` is its one caller outside tests), and, for an accepted `date`,
`ActivityRepo::accept`, which writes the answer in the transaction that
opens the date; `store_action_response` is then skipped. A refused `date`
goes through the first.

On an action turn that reaches a reply, a missing judge answer settles as
`accept` (`pde::settle_action_response`), and so does a failed judge call or
a deployment with no judge (`pde::decide`). Only a turn that ghosts or
answers a product question leaves the action without a response.

Every value the engine keeps about how she sees the user is per
relationship (`engine.companion_affinity`, one row per session). Nothing is
kept per user outside the insight and world tables.

## 3. The value

- A `double precision` in `[-1, 1]`, default `0`, one per user.
- **Where:** a new table `engine.user_metadata`, one row per user, keyed by
  `user_id` *(owner's ruling)*. It is the home of every fact the engine
  keeps per user from now on, and the one table where the rule against new
  external-identity columns in `engine.*` is set aside *(owner's ruling)*.

  ```sql
  CREATE TABLE engine.user_metadata (
      user_id    uuid PRIMARY KEY,
      fame       double precision NOT NULL DEFAULT 0
                 CONSTRAINT user_metadata_fame_range CHECK (fame >= -1 AND fame <= 1),
      updated_at timestamptz NOT NULL DEFAULT now()
  );
  ```

  One typed column per fact *(engine's call)*: a later per-user fact adds a
  column. `user_id` carries no foreign key, as no `engine.*` column
  referencing a user does.
- A user with no row reads as fame 0. The row is created by the first
  answer that moves fame.
- **No decay** and no reset. Deleting a session or a persona leaves fame
  where it is: the value is the user's, not the relationship's.
- **Erasure.** `erase_user` deletes the row (a `DERIVED` entry by
  `user_id`), and the write of §4 creates or moves no row for an erased
  user, as every other deriving write does (`engine.user_erasures`).

## 4. How it moves

Fame moves when an action's answer is stored on the user's row, and only
then. Each answer has a value:

| answer | value |
|---|---|
| `refuse`, any action | −0.01 |
| `accept`, a `sex_together` or a lifted turn | +0.01 |
| `accept`, tier 1 | +0.01 |
| `accept`, tier 2 | +0.02 |
| `accept`, tier 3 | +0.03 |

*(Owner's rulings: every refusal costs 0.01; the more intimate the accepted
action, the more it adds; three tiers at 0.01 / 0.02 / 0.03; a
`sex_together` and a lifted turn add the lowest.)*

**A lifted turn** is one where `goodwill::lift_of` returns anything but
`Lift::None`: the user's `fkk` undresses this pair on this action, or
unprotected sex from a pair that reads as compatible. `sex_together` is
named beside it because a protected one is not lifted and is excepted all
the same.

**The tiers**, for every other accepted action *(owner's ruling on the
grouping; the predicates are the engine's)*:

- **Tier 3:** a gesture with the passion attribute
  (`UserAction::is_passion`: `french_kiss`, `tease`, `lick`, `touch`,
  `ask_massage`), and an `ask_wear` whose style is in the passion group.
- **Tier 2:** `kiss`, `hug`, `hug_from_behind`, `strip`, `ask_strip`,
  `fall_asleep_together`, and every action whose group is naturism
  (`UserAction::group() == Some(ActionGroup::Nude)`: the shower and the bath
  together, the naked together actions, an `ask_wear` of a naturism style).
- **Tier 1:** everything else: `give`, `gift`, `date`, `custom`, `photo`,
  `pat`, `wink`, `blink`, `ask_dancing`, `ask_wear_accessory`, `propose`,
  the social actions (`bluff`, `threaten`, `trick`, `challenge`, `bet`,
  `play_mahjong`, `play_poker`, `challenge_cooking`), and every together
  action or `ask_wear` in the general, outdoor or thrill group.

**Two actions move nothing either way:** `tip` *(owner's ruling)* and
`break_up` *(engine's call: an accepted break-up is no credit to the user,
and a refused one no fault)*.

**Every stored refusal counts**, whoever refused: a rule before the judge
(a world that has no such thing, a status that does not allow the ask, a
date she is offline for, an incompatible pair's `strip`, a give the habit
roll turned down), the taste roll, the roll of §5, or the judge *(engine's
reading of "every refusal costs 0.01")*. The 0.01 is flat: the relief
v3.1.3 gives a refusal's drop (`goodwill::drop_relief`) is about the bond
and chemistry lines and does not touch it.

**The stored answer is the rule.** An `accept` nobody decided (a missing
judge answer, a failed judge call, a deployment with no judge; §2) is
stored as an accept and counts as one *(engine's call: the row does not
record who decided, and telling the two apart would need a flag carried
from the verdict to both write sites)*. On a deployment with no judge fame
therefore falls only by rules and rolls.

**What stores no answer moves nothing:** a turn that ends in an error, a
turn that ghosts or answers a product question, a turn with no action.

**Stored once.** The move is the value of the answer now stored less the
value of the answer the row held before (0 when it held none), clamped to
`[-1, 1]` after adding. A re-run turn that stores the same answer again
moves nothing, and one that flips the answer moves fame by the difference
*(engine's call)*. Both answers are valued at the accept value of the
storing turn: the row does not keep what an earlier accept was worth, so a
re-driven turn whose lift changed in between (the pair's compatibility
moved) and whose answer flipped is off by the difference of the two accept
values, 0.02 at most *(engine's call: accepted, not stored per message)*.

**Where:** in the transaction that stores the answer, at both sites of §2,
through one shared in-transaction helper *(engine's call)*: inside
`set_action_response`, and inside `ActivityRepo::accept` for an accepted
`date`. In each, the user's `user_metadata` row is locked last (after the
instance, the affinity or session row, and the message row), and the old
answer is read under the message row's lock, before the write that replaces
it; that lock is the one the answer's own write takes (`FOR NO KEY UPDATE`),
so an insert that references the message does not wait on it. The caller
hands in the action's accept value, or nothing for `tip` and `break_up`;
the helper works out the move from the old and new answers and upserts the
row with `fame = GREATEST(-1, LEAST(1, fame + move))`. A row that carries no
action moves nothing, as no answer is written to one.

`ActivityRepo::accept` stores `accept` whether or not a date opens (another
date still on, the parent archived): fame moves by the stored answer there
too. The helper's own erasure guard (§3) is what moves nothing for an
erased user, in that branch as everywhere. An action on a date moves fame
as any other.

## 5. What it changes

One roll, as today, on an action turn no rule refused and the taste roll
left to the judge. On a turn that is **not** lifted and whose action is
**not** a `sex_together`, the roll reads the sum of what goodwill and fame
each bring *(owner's ruling: one roll, the two added so that one can cancel
the other)*:

```
net = 0.3 · g + FAME_SCALE · f
net > 0 and r < net    → accepted before the judge
net < 0 and r < |net|  → refused before the judge
otherwise              → the judge decides
```

with `g` the session's goodwill and `f` the user's fame, both as read at
the start of the turn, and `r` uniform in `[0, 1)`.

- `FAME_SCALE = 0.3`, the same as goodwill's two scales *(engine's call)*.
  At `g = 1, f = 1`, 60 % of the turns the judge would have decided are
  accepted outright; at `g = 1, f = −1` the two cancel and the judge
  decides every one.
- With `f = 0` the roll is today's goodwill roll, threshold for threshold.
- **A lifted turn and a `sex_together` do not read fame.** Their roll is
  v3.1.3's, unchanged: `goodwill::accept_chance` and the refuse zone of
  negative goodwill above it.
- `break_up` and `propose` stay with the judge alone, as today. A `propose`
  still moves fame by its stored answer (§4).
- The outcome joins the taste roll's path exactly as the goodwill roll's
  does today (`decided_before_judge`, `apply_forced_accept` /
  `apply_forced_refusal`); the judge is told the outcome, never fame.

Fame changes nothing else: not the offline reply, not the ghost roll, not
the taste roll, not what a refusal costs on the two lines.

## 6. Reading fame on a turn

One read of `engine.user_metadata` by `user_id`, on a turn that carries an
action, before the roll. A turn without an action reads nothing more than
today. A failed read counts as fame 0 and is logged, as the other reads of
that block fail open *(engine's call)*.

## 7. Wire and readout

- **Affinity reads.** `GET /bff/v1/comp/affinity/{session_id}` and the
  user-scoped affinity list each gain a top-level `fame` (a number, 0 for a
  user with no row), beside `session_id` / `user_id`. It is not a field of
  `AffinitySnapshot`: the snapshot is the relationship, and is also sent in
  stream frames that have no fame to hand *(engine's call)*.
- **Decision audit.** On a turn that read fame, the decision event's
  `inputs` carries `fame` beside `goodwill`. `goodwill_roll` keeps its name
  and its values (`accept`, `refuse`, `offline_reply`) and reports the roll
  of §5 *(engine's call: the key is what replay already reads)*.
- No stream frame changes. `action_response` is as today.

## 8. Migration and deployment

Migration `0100`: the table of §3, with a comment on the table and on the
column. Additive: an older image never names the table. Run the migration
before the new image serves. Rollback: run the previous image; the table
stays and nothing reads it.

## 9. What a replay shows

On a production deployment over 45 days: 1,681 answered actions from 21
users, 80 % accepted. Replayed with the values of §4 (tiers approximated
from the action type): the median user ends at +0.15, three of the 21 end
below zero, and of the six users with 30 or more answered actions four end
at 0.99 or above. What an accepted `sex_together` or `fkk` turn adds (0,
0.01 or 0.05) moves no user's end value by more than 0.07. The owner chose
the steps with these numbers in view: at this accept rate fame is, for an
active user, a lift earned over a hundred or so actions, and a brake for
the few who are mostly refused.

## 10. Approaches

**Where the value lives.**
- *A table keyed by user* (chosen, as `engine.user_metadata`): one row, one
  atomic upsert, survives a deleted session. Costs one exception to the
  external-identity rule, which the owner confined to this table.
- *A share per relationship, summed:* a column on `companion_affinity`
  holding what that relationship contributed, fame the clamped sum over the
  user's rows. No new identity column and erasure for free, but deleting
  the relationship that was refused most washes the fame, and a sum clamped
  on read can bank far past ±1.
- *Folded from the rows on read:* every answered action of the user, in
  order, each turn. Unbounded reads and a clamped running sum SQL cannot
  aggregate, the reason goodwill is a column.

**How fame meets goodwill in the roll.**
- *One roll on the sum* (chosen): negative fame can cancel positive
  goodwill, which is what makes it a balance.
- *One roll, each its own zone:* accept zone from the positive parts, then
  a refuse zone from the negative parts. At `g = 1, f = −1` she accepts
  30 % and refuses 30 %: fame never undoes goodwill.
- *A second roll after goodwill's:* the same weakness, and two draws to
  audit.

**What an accept adds.** Three tiers by the action (chosen); two tiers;
or by the relationship's tier instead of the action, which would make the
same gesture worth more in an old relationship than a new one and tie a
per-user value back to one relationship. For `sex_together` and the lifted
turns: the lowest tier (chosen), the highest, or nothing; §9 shows the
choice barely moves the value, so it was made on meaning: they count, but
are not the fastest way to earn what they cannot spend.

## 11. Left to the builder

The module layout in `eros-engine-core` (a `fame` module with the
constants, the tier of an action and the value of an answer as pure
functions; whether the roll of §5 stays `goodwill::action_roll` with one
more argument); the SQL shape of the move (one statement with the message
update or one beside it, as long as it is in the same transaction and reads
the old answer under the row's lock); whether the read of §6 is its own
query or rides on one the action turn already makes; the repo type for
`user_metadata`; the tests. The docs pass (`affinity-model.md`,
`api-reference.md`, `llm-audit.md` and their translations, and a
`docs/migrating` note for the migration and the new field) goes in a
separate docs PR after the code PR, and the web side gets an issue for the
new field.
