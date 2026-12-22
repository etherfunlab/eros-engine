# Relations between personas: Frith and Philia — Design

- **Date:** 2026-12-22
- **Status:** Approved
- **Type:** Engine change. One migration (three tables). Three new routes.
  Prompt change in 1:1 chat, group chat and the World system, each only when
  the pair has a relation. No card version.
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-07-21-world-memories-design.md` (the director round),
  `2026-10-12-group-chat-design.md`,
  `2026-08-13-affinity-30-grade-pipeline-design.md` (grades to deltas),
  `2026-11-23-affinity-50-design.md` (status, cold war, composed relations),
  `2026-12-08-affinity-51-design.md` (tiers below zero).
- **Depends on:** issues #738 (the roster follows recent chat) and #741 (the
  first round must not delete). #739 and #740 come first as well, since this
  makes the director's reply longer.

Marks: *(owner)* is the owner's ruling. *(proposed)* is this document's call,
approved with the design.

**Who decides what** *(owner)*: what the engine cannot judge, a model judges;
what a model cannot compute, the engine computes. Who a persona takes to, and
how, is judged by the director from her card. Scores, tiers, thresholds and
transitions are computed by the engine.

## 1. Intent

Since v3.0.0 the World system is the world where personas meet; each
persona's own world is on her card. What two personas are to each other has
no home of its own: it sits inside `world_states.seed`, free-form JSON the
director rewrites whole each round and the engine never reads. The engine
cannot say what A is to B, a relation can vanish when one of them leaves the
roster for a round, and a deployment without the World system has no
relations at all.

This adds a relation layer with two parts *(owner)*:

- **Frith**: the given bond. Fixed free text ("sisters", "colleagues"). It
  needs no World system.
- **Philia**: the grown bond. With the World system it evolves in World
  Memories, on the same mechanism as affinity: a bond line, a chemistry
  line, and a relationship status.

The layer is upstream of World Memories: the director reads relations from
it and moves them through it *(owner)*.

**Goals.** One authoritative row for what a pair is. Relations that survive a
change of roster. A speaker who knows where she stands with the others, in a
group and in 1:1. Movement that follows from something that happened.

**Non-goals.** Group chat or 1:1 chat moving Philia; jealousy as a mechanic;
relations for BYOC personas; goodwill, fame, ghosting, warmth, needs or time
decay between personas; relations in voice; a relation graph UI.

**Anti-goals.** Relation state recalled by similarity, so that it is present
on some turns and absent on others. A second copy of a relation in `seed`. A
persona who knows another's private feelings about her.

## 2. Approaches considered

| | How | Trade-off |
|---|---|---|
| **A, chosen** *(owner)* | One table for Frith, one for Philia. The director grades the pairs that met, in the call that writes the script; the engine owns every number. | No extra call. A longer director reply; a bad entry is dropped alone. |
| B | Tables as in A; a separate judge reads the finished script. | One more call per owner per round. The judge could later read group chats. |
| C | One table; grading as in A. | Simplest read. Caller and engine write the same row, so an edit to Frith can disturb Philia. |

**Storage.** Current relations are rows read by pair, never by similarity
*(proposed; the owner left storage open)*. Past episodes are already recalled
by vector: `engine.world_memories` holds script fragments per persona, and a
persona recalls only her own. No new embeddings.

## 3. Frith

One text per pair, symmetric: it describes both, by name where direction
matters ("林若岚是阿史那·云的上司").

- `content`: 1–200 chars after trimming, no control characters.
- `kin`: boolean, default `false` *(proposed)*. The engine cannot read
  "sisters" out of free text, and without this the chemistry line would grow
  between them. §7.1 says what it does.
- Written by the caller through the routes of §9. The engine never writes it.
- Keyed by the user's own instances, not by the card *(proposed)*: a card is
  shared by every user who holds it.

Frith is canon wherever it is read. A director may build on it and may not
contradict it.

## 4. Philia

One row per pair, holding:

- **Two directions** *(proposed)*: what A feels for B, and what B feels for
  A, each with the four line axes (`trust`, `intrigue`, `intimacy`,
  `tension`). Bond and chemistry, their tiers, labels and composed relation
  are computed by the functions affinity uses, and are not stored. One-sided
  feeling is therefore possible.
- **One status and one cold war**, shared by the pair: `RelationshipStatus`
  and `cold_war_since`, as in affinity 5.0.

Not carried over: warmth, stored patience, goodwill, the feeling clause.

A pair with no row are strangers. A row is created the first time the pair is
settled (§6).

**When it is read.** Philia is World system content. The chat side reads it
only where it would read `[world_memories]`: `[tasks.world_director]`
configured, `WORLD_DISABLED` and `WORLD_PROMPT_DISABLED` unset, and the owner
enrolled. Unlike that block it does not need her to have a digest, so a
persona who has left the roster keeps her relations. Otherwise only Frith is
read. Leaving the World system keeps the
rows, frozen, and enrolling again continues from them.

**When it is deleted.** With either instance (`CASCADE`), on user erasure,
and on a change of custom worldview, together with the owner's other world
content. An owner's first round deletes nothing (#741). Archiving a persona
keeps her rows; readers skip a pair with an archived side.

## 5. Tables

One migration, the next free number.

```sql
CREATE TABLE engine.persona_friths (
    a_instance_id uuid NOT NULL REFERENCES engine.persona_instances (id) ON DELETE CASCADE,
    b_instance_id uuid NOT NULL REFERENCES engine.persona_instances (id) ON DELETE CASCADE,
    content       text NOT NULL CHECK (char_length(content) BETWEEN 1 AND 200),
    kin           boolean NOT NULL DEFAULT false,
    created_at    timestamptz NOT NULL DEFAULT now(),  -- kept by a replace
    updated_at    timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (a_instance_id, b_instance_id),
    CHECK (a_instance_id < b_instance_id)
);
CREATE INDEX ON engine.persona_friths (b_instance_id);

CREATE TABLE engine.persona_philias (
    a_instance_id  uuid NOT NULL REFERENCES engine.persona_instances (id) ON DELETE CASCADE,
    b_instance_id  uuid NOT NULL REFERENCES engine.persona_instances (id) ON DELETE CASCADE,
    -- a's feeling for b, then b's for a
    ab_trust double precision NOT NULL DEFAULT 0,  ab_intrigue double precision NOT NULL DEFAULT 0,
    ab_intimacy double precision NOT NULL DEFAULT 0, ab_tension double precision NOT NULL DEFAULT 0,
    ba_trust double precision NOT NULL DEFAULT 0,  ba_intrigue double precision NOT NULL DEFAULT 0,
    ba_intimacy double precision NOT NULL DEFAULT 0, ba_tension double precision NOT NULL DEFAULT 0,
    status         text NOT NULL DEFAULT 'none',
    cold_war_since timestamptz,
    created_at     timestamptz NOT NULL DEFAULT now(),
    updated_at     timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (a_instance_id, b_instance_id),
    CHECK (a_instance_id < b_instance_id)
);
CREATE INDEX ON engine.persona_philias (b_instance_id);

CREATE TABLE engine.persona_philia_events (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    a_instance_id uuid NOT NULL,
    b_instance_id uuid NOT NULL,
    content       text,               -- what happened; NULL on a start-only row
    verdict       jsonb NOT NULL,     -- the accepted entry: start, grades, patience, ask
    state_before  jsonb,              -- NULL when the row was created by this event
    state_after   jsonb NOT NULL,
    generation_id text,
    created_at    timestamptz NOT NULL DEFAULT now(),
    FOREIGN KEY (a_instance_id, b_instance_id)
        REFERENCES engine.persona_philias (a_instance_id, b_instance_id) ON DELETE CASCADE
);
CREATE INDEX ON engine.persona_philia_events (a_instance_id, b_instance_id, created_at DESC);
```

No `owner_uid`: the instances say whose they are. Both sides of a pair belong
to one owner, enforced on write. All three tables join the erasure list,
reached through the instances, and get row-level security as their
neighbours have.

`persona_philia_events` is also the readout: every movement can be replayed
from it. It has no retention limit.

## 6. The director round

### 6.1 What it reads

The payload gains `relationships`: one entry per pair of roster members that
has a Frith or a Philia. The key is absent when no pair has one.

```json
{ "a": "<instance_id>", "b": "<instance_id>",
  "frith": "林若岚是阿史那·云的姐姐", "kin": true,
  "status": "伙伴", "cold_war": false,
  "a_to_b": { "bond": "知己", "relation": "知音" },
  "b_to_a": { "bond": "密友", "relation": "死党" },
  "recent": [ { "when": "2天前", "content": "…" } ],
  "open_asks": [ { "from": "<instance_id>", "ask": "partner_up" } ],
  "needs_start": false }
```

- `bond` and `chemistry` are the tier labels, never numbers. `chemistry` is
  absent for kin.
- `recent` holds the newest three events with content.
- `open_asks` lists the asks §7.3 allows this round, so the director does not
  write a confession the engine will discard.
- `needs_start` is §6.3's condition.

The wording changes in three places, for every owner whose roster has two or
more members:

- The header of a first round no longer asks for initial relations in `seed`: 初始化这个世界：根据下列角色设定安排他们如何相遇（seed），并生成当期剧本。
- Rule 2 becomes: `seed` 只描述角色如何相遇与剧情弧线，供下一轮延续；角色之间的关系以 relationships 为准，不写进 seed。
- A new rule: relationships 里的 frith 是既定事实，不可改写；没有列出的两人互不相识。她们怎么来往、会不会动心，由各自的人设决定。本轮有来往的每一对，在 pairs 里输出一条：content 写发生了什么，再分别给出两个方向的评分。没有来往的不要输出。content 只写两人都知道的事，一方没有说出口的心意写进她自己的 script_fragments。告白、结伴、求婚、分手只能取自 open_asks。

Personas with no Frith start as strangers *(proposed)*: this is the world
where they meet. For a world already running this restarts its relations. A
`seed` written before this change may still describe them; the rule above
makes `relationships` win, seeds are not migrated, and the migration guide
says so.

### 6.2 What it returns

A new optional array, `pairs`:

```json
{ "a": "<id>", "b": "<id>",
  "content": "若岚替云垫了药钱，云记成欠账",
  "a_to_b": { "trust": 1, "intrigue": 0, "intimacy": 0, "tension": 0, "patience": 2 },
  "b_to_a": { "trust": 2, "intrigue": 1, "intimacy": 0, "tension": 0, "patience": 3 },
  "ask": { "from": "<id>", "kind": "partner_up", "accepted": true },
  "start": { "status": "partner",
             "a_to_b": { "bond": 3, "chemistry": 1 },
             "b_to_a": { "bond": 3, "chemistry": 1 } } }
```

- Grades run −4..=4, whole numbers, 0 meaning nothing of the kind, with the
  affinity judge's meanings. A missing grade is 0. `patience` runs 1..=3 and
  a missing one is 2.
- `ask` and `start` are optional. An entry has `content`, or `start`, or both.
- Entries are read one at a time, as `posts` are. One that does not
  deserialize, names an instance outside the roster, names one persona twice,
  repeats a pair, or has neither `content` nor `start` is dropped with a
  warning. It never fails the round.
- `content` is trimmed and cut at 200 chars.

### 6.3 Start

A pair with a Frith is seated once from `start`: "sisters" should not begin as
strangers. The condition is a Frith with no event carrying a `start` since
the Frith's `created_at`. So a Frith written after the two have already met
seats them too, replacing the position they had *(proposed)*. The director picks tiers and the engine seats
each line at the middle of its tier, both axes equal.

Bond is one of −2, 1, 2, 3, 4 and chemistry one of 1, 2, 3, 4; anything else
is clamped to the nearest. Tier 5 has to be earned *(proposed)*. `status` is
any relationship status, default `none`. A `start` outside that condition is ignored. A pair the director skipped is asked
for again next round. When the same entry also has grades, the start applies
first.

Replacing a Frith's text or deleting it does not reseat Philia. Deleting it
and writing it again does.

## 7. How Philia moves

### 7.1 Kin

While the pair's Frith has `kin = true`, both chemistry lines read as 0 and
romantic statuses read without their romance: `dating`, `engaged` and `ex` as
`none`, `fwb` as `partner`, `situationship` as `peer`. Settlement works from
these readings and stores them; `intimacy` and `tension` grades are ignored
and only `partner_up` and `break_up` can be asked.

### 7.2 One settlement

For each direction, from its position before the round:

1. Grades go through `grade_turn` with the deployment's affinity tuning, no
   rule deltas, no pending balance (threshold 0), boost 1.0. §7.5 then bounds
   what chemistry may gain.
2. While a cold war is on, positive line deltas are halved.
3. `cap_line_shift` holds each line to one tier per round.
4. The status ask, if any, is settled (§7.3), and its cost applied.
5. The cold war is re-read (§7.4).

One meeting counts as one graded turn *(proposed)*. At grade 1 on both axes
of a line, bond reaches tiers 2, 3, 4 and 5 after 2, 6, 13 and 28 meetings;
chemistry after 6, 17, 39 and 80. At grade 2 the counts halve. A round is a
day by default, and only pairs that met are graded.

There is no decay over time *(proposed)*: rounds are far apart, an owner may
leave and return, and a pair drifting apart is something the director can
write.

### 7.3 Asks

`confess`, `partner_up`, `propose` and `break_up`, on the transition table of
`relationship::settle`. An ask is open from one side when
`StatusAsk::asked_from` allows it and, on that side's own direction before
the round (§7.5 can close `confess` and `propose`):

| ask | needs |
|---|---|
| `confess` | chemistry leads, tier ≥ 3, no cold war |
| `partner_up` | bond leads, tier ≥ 3, no cold war |
| `propose` | chemistry tier ≥ 4, no cold war |
| `break_up` | a cold war is on, and the asker's side meets `wants_break_up` since the anchor of §7.4 |

*(`propose` is proposed; the others are the engine's own thresholds for her
asks to the user.)*

`open_asks` looks at one pair at a time. The director sees every pair's status
and decides whether a persona has more than one partner.

An ask that is not open is discarded; the entry's grades still count. The
cost of a refusal falls on the asker's direction: `confess` one tier of
chemistry, `propose` one tier of each line, `partner_up` nothing. An accepted
`break_up` lands both directions' chemistry on `BREAK_UP_CHEMISTRY`. One ask
per pair per round.

Compatibility of gender or orientation is left to the director, who reads
both cards *(proposed)*.

### 7.4 Cold war

Each direction's patience levels are read from the pair's events since the
anchor: the newest event that changed the status or started or ended a cold
war, as for her and the user. A cold war starts when either direction meets
`cold_war_starts`. It ends when both directions meet `cold_war_ends`, each by
its own card's `avoidant`, or on an accepted `break_up`; a refused one leaves
it on.

### 7.5 When she is with the user

Her status with the user, read at the round from her 1:1 session, bounds her
own chemistry toward other personas *(owner)*:

| her status with the user | her chemistry toward another persona | `confess`, `propose` |
|---|---|---|
| `dating`, `engaged` | does not rise; can fall | makes none, accepts none |
| `fwb`, `situationship` | moves, held at tier 4 at most | makes none, accepts none |
| `ex` | open | open |
| `none`, `partner`, `peer` | open | open |

- Where it is open, the engine sets no limit of its own: how she gets on with
  others is her character and the director's *(owner)*. The scoring of §7.2 and
  the thresholds of §7.3 apply as everywhere.
- Others may still fall for her: only her own direction is bounded. An ask to
  her is not in `open_asks` either, so one the director writes anyway is
  discarded and costs the asker nothing.
- Bond is never affected.
- Nothing is undone. Chemistry already above the cap stays where it is and
  does not rise, and a status two personas already have stands *(proposed)*.
- A `start` is exempt: it reads the Frith, which is the caller's own word
  *(proposed)*.

### 7.6 Writing

All of it goes into the transaction of `persist_round`, under the same claim
token: rows created or updated, one event row per settled entry. A round that
loses its claim writes nothing.

## 8. Who reads it

Every reader takes Frith and Philia for the personas concerned in one query.
A failed read omits the lines with a warning and never blocks a reply. With
no relation, the chat, group and stories prompts are byte-identical to
today's; the world director's and the town's change as §6.1 and this section
say.

**A speaker reads only her own direction.** The other's feeling for her
reaches her through what happens, not through a label.

One line, used in chat and groups. Each part appears only if it exists:

```
阿史那·云：{frith}。你们现在是{status}（正在冷战）。对你来说，TA是{composed relation}。最近：{latest event}
```

- **1:1 chat.** A block `[acquaintances]`, ahead of `[world_memories]`, under
  `（你认识的人和你们的关系；聊到时自然带出，不必特意提起）`. At most eight
  lines, most recently updated first. On both prompt paths that carry
  `[world_memories]`.
- **Group chat, the speaker.** The member lines of `[群聊]` gain the line
  after the personality. No `[acquaintances]` block for members present;
  personas not in the group are left out.
- **Group chat, the director.** A `[成员关系]` section after `[成员]`: one line
  per related pair, by handle, with Frith, status, cold war and both
  directions' composed relation. The director casts, so it sees both sides;
  the section closes with 各人的心意只有本人知道，不要写进别人的 inner_state。
- **Stories director.** `persona.friths`: name and text for each Frith, so
  that a life does not contradict it. Not Philia.
- **Town.** The comment round's payload gains the same `relationships` as
  §6.1 without `open_asks` and `needs_start`, and the reply payload the
  author's own lines. Rule 2 of the comment round reads `relationships` in
  place of `seed`.

## 9. Routes

Under the JWT tree, with the ownership rules of the items routes. The path is
symmetric: either persona can be the first.

- `GET /v2/comp/instance/{instance_id}/relations` lists her relations with
  active personas: the other's instance id and name; `frith` (`content`,
  `kin`, `updated_at`) or `null`; `philia` or `null`. `philia` holds
  `status`, `cold_war`, the latest event's text and time, and, for each
  direction, `bond_label`, `chemistry_label` and `composed_relation` keys.
  No scores. `philia` is `null` for an owner who is not enrolled.
- `PUT /v2/comp/instance/{instance_id}/relations/{other_instance_id}/frith`
  with `{ "content", "kin" }` creates or replaces.
- `DELETE` on the same path. `404` when there is none.

`404` for an unknown or archived instance on either side, `403` for another
user's, `422` for the same instance twice, a BYOC instance, or a bad
`content`. No route writes Philia.

## 10. Configuration

No new task, no new environment variable. Frith has no switch: with no rows
it does nothing. Philia follows the World system's own. An operator's
`filter_prompt` for `world_director` should not contradict §6.1, and its
`max_tokens` needs room for `pairs`; the docs say so.

## 11. Order of work

After life choices 2.0 is finished and #738–#742 are in `dev`, one pull request
at a time:

1. Tables, erasure, Frith routes, and Frith's readers in chat, groups and the
   stories director.
2. Philia: the pure rules in `eros-engine-core`, the director round, town.
3. Philia's readers in chat and groups, and in `GET`.
4. Documentation (`world-system`, `group-chat`, `api-reference`, both
   languages) and a migration guide.

Between 1 and 2 the World director does not read Frith.

## 12. Testing

- Core: a direction moves exactly as affinity does for the same grades; the
  one-tier cap; each ask open and closed; kin readings; cold war from either
  side and ending on both.
- Store: pair order on write; both sides one owner; a lost claim writes no
  Philia; a worldview change clears Philia and keeps Frith; the first round
  clears neither; erasure clears all three.
- Server: a bad `pairs` entry is dropped and the round persists; `start`
  only under §6.3's condition, a late Frith included; chat, group and stories
  prompts byte-identical with no relation; Philia absent when unenrolled or `WORLD_PROMPT_DISABLED`; a
  speaker's prompt never holds the other direction.

How the relations read in scripts and replies is for the owner to judge.

## 13. Left to the builder

Module names and types; whether a direction is a small struct converted to
`Affinity` or the functions are made generic, provided no formula is copied;
query shapes; the exact form of `verdict` and the state snapshots.
