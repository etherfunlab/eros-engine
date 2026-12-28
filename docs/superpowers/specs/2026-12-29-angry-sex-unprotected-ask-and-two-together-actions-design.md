# Angry sex, her ask without protection, and two together-action changes

## 1. Intent

Her ask to bed has one form, raised when things are warm. Two things are missing: a version
that goes further for a pair that is closer, and one that comes out of temper instead of
warmth.

Goals:

- For a pair one tier closer, her ask to bed is without protection. She does not say so when
  she asks. The user finds out from her answer to the yes: it is a surprise.
- When she is upset she may ask for sex out of temper. Her opening line says it plainly.
- No client changes for either: both are the `sleep_together` ask the client already draws.
- `quarrel_together` goes. `streak_together` is a thrill, not naturism.

Not goals: angry sex as something the user can ask for; a new life-choice kind; showing the
variant in any response.

A failure even if it works: the surprise given away, in the ask or in an API field.

## 2. Approaches

| | Trade-off |
|---|---|
| **A. `sleep_together` with a `variant` column** (chosen by the owner) | One migration. Clients draw both as the ask they know. Every rule that differs reads the variant. |
| B. Two new kinds | No migration. Clients need copy for each first, and the kind on the wire gives the surprise away. |

One column holds both facts, since an angry ask is always without protection.

## 3. Storage

Migration `0112`:

- `engine.life_choices.variant text`, null for an ordinary ask.
- `CHECK (variant IS NULL OR (kind = 'sleep_together' AND variant IN ('unprotected', 'angry')))`.

`variant` is in no response, receipt or stream frame, and not in the OpenAPI document.

## 4. The ask without protection

Decided when she asks, inside the existing `sleep_together` trigger. The ask is `unprotected`
when all of these hold, on top of every condition of the ordinary one:

| | Ordinary ask | Without protection |
|---|---|---|
| Chemistry tier | 3 (`partner`: 4) | 4 (`partner`: 5) |
| Bond tier | none | 3 |

- Her `risky`, as her worlds leave it, is not `dislike`.
- A card with `is_virgin: true` has had an ordinary ask of hers accepted, in any session with
  the user. An `angry` ask does not count, nor does the user's own `sex_together`.
- It is not settled (below).

When they do not all hold, the trigger goes on to the ordinary ask as today.

**Settled, by variant.** Today one accepted or ignored `sleep_together` ends her asking for
good, which would keep the upgrade from most pairs it is meant for. So:

| | Settled by |
|---|---|
| Ordinary | an accepted or ignored ordinary or `unprotected` ask, or an accepted `sex_together` of the user's |
| `unprotected` | an accepted or ignored `unprotected` ask, or an accepted `sex_together` of the user's with `protection: false` |

An `angry` ask settles neither. On a card with `is_virgin: true` the user's `sex_together` does
not settle the ordinary ask: that ask is her only way to the next one, and would otherwise
never come. An ignored one settles it as for any card, and closes that way in the session.

**With `no_contraception` among her worlds** protection means nothing, and the same ask, under
the same conditions, is for rough sex instead. It is stored as `unprotected` all the same; the
wording follows her worlds when she answers.

**What she says.** The ask's cue is the ordinary one, unchanged, and nothing the user sees
hints at the difference. The cue of her reply to a yes is
`（对方答应了你的邀请，你们这次不戴套。）`, or with `no_contraception`
`（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）`. The cue after a no is today's. The reply to a yes
stays an `erotic` moment. A no drops chemistry one tier, as today.

## 5. Angry sex

### 5.1 When she asks

Checked after each judged turn: after her arrest ask and her break-up ask, before her
confession. All of these must hold:

1. A cause (5.2).
2. The pair is romance-compatible.
3. More than 50 messages between her and the user (5.3).
4. No angry ask of hers in the last 3 days, in any session, whatever became of it.
5. Her period is not under way, and the pair is not in the water or in bed.
6. The runway every ask needs: nothing pending, no separation, no date, a 1:1 text session of
   a genome instance.
7. The draw (5.4).

A cold war does not hold it back, but on the turn that starts one she says only that. It reads no relationship status, no warmth, no want and
no card key. It is hers alone: no user action asks for it.

### 5.2 Causes

| Cause | Holds when | Draw fixed by |
|---|---|---|
| A bad event | the newest event of the kinds below started within the last 60 minutes | the event's id |
| Bad feelings | three or four of `anxiety`, `dejection`, `irritability` and `fear` read `high` as the turn left her, and fewer than three did before it | the user message's id |
| Woken | this turn's message woke her, and chemistry is at tier −1 or below | the user message's id |

The kinds: `want_quarrel`, `want_quarrel_stranger`, `want_quarrel_superior`,
`want_quarrel_client`, `scolded_by_stranger`, `scolded_by_superior`, `scolded_by_client`,
`hit_stranger`, `hit_superior`, `hit_client`, `got_hit_by_stranger`, `got_hit_by_superior`,
`got_hit_by_client`, `irritable`, `ex_message`, `ex_wants_back`, `breakup`,
`police_encounter`.

With several causes, the first in the table's order is the one drawn. On a woken turn she
still asks for nothing else. Without her state (no PDE judge in the deployment, or a failed
read) the feelings cause does not hold; the other two do not need it.

The turn's label moves her feelings and is written beside the affinity evaluation, in no fixed
order. All her asks therefore run after both have finished, so that each reads the state the
turn really left and the crossing to three is seen on its own turn. An ask then comes later by
however long the label takes.

### 5.3 Counting messages

Messages of the user and of hers, over all her 1:1 text sessions with the user. The rows of a
burst answered as one turn count as one message. Product-help rows do not count.

### 5.4 The chance

`min(1, 1/4 + drop_relief(goodwill, bond tier, chemistry))`, where `drop_relief` is the
existing share taken off a refusal's drop: `0.5 × max(goodwill, 0)`, plus 0.1, 0.2 or 0.3 at
bond tier 3, 4 or 5. One draw per cause, fixed by the id in 5.2, so later turns in the hour do
not roll the same event again.

### 5.5 What she says and what it does

The ask and her reply to either answer are `emotional` while `tones.emotional` is above 0, and
never `erotic`. With that tone off they are ordinary messages.

| | Cue |
|---|---|
| The ask | `（你心里憋着一股火，不想讲道理，只想和对方狠狠做一场，把火发泄出来。你直接开口，问对方来不来，希望对方给你一个答复。）` |
| A yes | `（对方答应了。你火气还没消，你们现在就上床，这次不戴套。）` |
| A no | `（对方没有答应，你的火气还没消。）` |

With `no_contraception` among her worlds, `，这次不戴套` is left out.

- A yes places `having_sex_together` as the ordinary ask does. It ends no cold war.
- A no costs nothing.
- An ignored ask costs nothing, as for every kind.

### 5.6 Her state after a yes

An accepted ask of either variant adds `play` +0.20 on top of what `having_sex_together`
does, as the user's accepted `sex_together` without protection does. The fold of her state
reads the variant of the choice that placed the event; nothing else is stored.

## 6. `quarrel_together` removed

- The action and the event kind `quarreling_together` go from the enums and the API. A client
  that still sends the action gets `422`.
- A stored message with it reads as one whose action this version does not know, and a stored
  event of the kind as no event.
- Her own events of wanting to quarrel stay.

## 7. `streak_together` in the thrill group

| | Naturism group (today) | Thrill group |
|---|---|---|
| Taste roll | `naturism` | `risky` |
| A refusal drops | bond and chemistry | bond |
| Her reply | always `emotional` | the turn's own tone |
| A drop of the chemistry tier | ends it | does not |
| The scene tasks | not told of it | told of it for the cooldown |
| The story director | not told | told, as of other thrills |
| Fame, in the roll before the judge | bond-and-body tier | ordinary tier |

Unchanged: any pair may, both are bare in the picture, `fkk` on it does nothing, and a jog with
`fkk` still undresses a compatible pair by half.

## 8. Rollout

- The migration only adds a nullable column. An earlier version reads both variants as
  ordinary asks.
- Breaking for clients: `quarrel_together` is `422`, so a client stops sending it before the
  engine is upgraded. A client that groups the actions moves the streak.
- Two PRs: sections 6 and 7, then 3 to 5. A migration guide covers both.

## 9. Calls made here, not by the owner

One column instead of two; settlement by variant, and a virgin's ordinary ask not settled by the
user's `sex_together` (4); no card key holding back angry sex; the 60 minutes; the order of the causes; a cold war not
holding angry sex back unless it started on that turn; her asks waiting for the label; `play` after a yes; the cue texts.
