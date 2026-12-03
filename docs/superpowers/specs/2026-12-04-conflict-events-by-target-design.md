# Conflict events by target — Design

- **Date:** 2026-12-04
- **Status:** Approved
- **Type:** Engine change. No migration. Breaking for a caller that names a
  deleted kind in `kinds`: the draw answers `422`.
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-10-15-life-events-v2-design.md`,
  `2026-11-12-emotional-event-messages-design.md`,
  `2026-11-16-prune-life-events-design.md` (what a deleted kind leaves
  behind), `2026-11-11-eight-short-events-and-hygienic-design.md` (the
  `employed` weighting).

## 1. Intent

A conflict event today has no one on the other side: "she had a row with
someone". The message it produces is vague, and it never involves the user.
Each conflict now names who it is with — the user, a stranger, someone above
her, or a client — and every conflict event is told in the `emotional` tone.
A moody persona gets into conflicts more often.

## 2. Goals, non-goals, anti-goals

- **Goals:**
  - replace `quarrel` with four kinds of wanting to quarrel, one per target,
    the user among them (§4.1);
  - split being told off, hitting and being hit by target (§4.1);
  - delete `scolded_superior` (§4.2);
  - tell every conflict kind, `got_bumped` included, in the `emotional` tone
    (§4.4);
  - weigh the conflict kinds by the card's `moody` key (§4.5).
- **Non-goals:**
  - No user target for being told off, hitting or being hit: the user did
    none of it, and the engine does not claim they did.
  - No split of `got_bumped`: it is an accident in the street, and stays one
    kind.
  - No new mechanism around wanting to quarrel with the user: no gate by
    intimacy, no affinity change of its own, no link to the cold war. Her
    message opens it; the user's replies are judged like any other turn.
  - No change to how often conflict comes up for a persona with no `moody`
    key and the default `employed` and `outdoorsy`: each family keeps its
    total base weight (§4.1). `employed` reaches only the superior and client
    targets and `outdoorsy` only the outdoor or indoor ones, so a card that
    sets either sees a family's total move: a `full_time` card about doubles
    hitting, being hit and wanting to quarrel (×2 to ×2.3), a `free` card
    cuts them to between a half and two thirds.
  - No rewrite of stored rows.
- **Anti-goal:** a second roll or a `target` column. The target is part of
  the kind.

## 3. Approaches

How often conflict comes up once six kinds become fourteen:

- **A — split each family's weight across its targets (chosen).** The family
  total is what it is today; cooldowns stay per kind. Smallest change. Two
  targets of one family can come up inside one cooldown.
- **B — give every new kind its family's old weight.** Conflict comes up
  three to four times as often and crowds out the other `short` kinds;
  hitting and being hit rise with it.
- **C — draw the family, then roll the target, with a cooldown shared by the
  family.** Exactly today's frequency, at the cost of a new stage in the
  draw.

## 4. Design

### 4.1 The kinds

Twelve new kinds; `scolded_by_superior` and `got_bumped` stay.

| Kind | Label | Category | Weight | Cooldown | Lasts | Place |
|---|---|---|---|---|---|---|
| `want_quarrel` | 想跟对方吵架 | `short` | 0.25 | 48 h | 1 h | neutral |
| `want_quarrel_stranger` | 想跟路人吵架 | `short` | 0.25 | 48 h | 1 h | outdoor |
| `want_quarrel_superior` | 想跟上级吵架 | `short` | 0.25 | 48 h | 1 h | indoor |
| `want_quarrel_client` | 想跟客户吵架 | `short` | 0.25 | 48 h | 1 h | indoor |
| `scolded_by_stranger` | 被路人骂了 | `short` | 1/3 | 72 h | 1 h | outdoor |
| `scolded_by_superior` (kept) | 被上级骂了 | `short` | 1/3 (was 1) | 72 h | 1 h | indoor |
| `scolded_by_client` | 被客户骂了 | `short` | 1/3 | 72 h | 1 h | indoor |
| `hit_stranger` | 打了路人 | `short` | 1/6 | 14 d | 1 h | outdoor |
| `hit_superior` | 打了上级 | `short` | 1/6 | 14 d | 1 h | indoor |
| `hit_client` | 打了客户 | `short` | 1/6 | 14 d | 1 h | indoor |
| `got_hit_by_stranger` | 被路人打了 | `mid` | 1/6 | 14 d | 4 h | outdoor |
| `got_hit_by_superior` | 被上级打了 | `mid` | 1/6 | 14 d | 4 h | indoor |
| `got_hit_by_client` | 被客户打了 | `mid` | 1/6 | 14 d | 4 h | indoor |

Wanting to quarrel has not happened yet: she is holding it in. The other
three families have happened.

The event message's cue states the fact and nothing else:

| Kind | Cue |
|---|---|
| `want_quarrel` | （你现在心里憋着火，很想跟对方吵一架。） |
| `want_quarrel_stranger` | （你刚在外面被一个路人惹到了，很想跟那人吵一架。） |
| `want_quarrel_superior` | （你现在对上级憋着火，很想跟上级吵一架。） |
| `want_quarrel_client` | （你现在对一个客户憋着火，很想跟那个客户吵一架。） |
| `scolded_by_stranger` | （你刚在外面被一个路人骂了一顿。） |
| `scolded_by_client` | （你刚被一个客户骂了一顿。） |
| `hit_stranger` | （你刚动手打了一个路人。） |
| `hit_superior` | （你刚动手打了上级。） |
| `hit_client` | （你刚动手打了一个客户。） |
| `got_hit_by_stranger` | （你刚被一个路人打了。） |
| `got_hit_by_superior` | （你刚被上级打了。） |
| `got_hit_by_client` | （你刚被一个客户打了。） |

Every new kind fits both worlds, has no gate, takes no one offline and is
always told.

### 4.2 Deleted kinds

`quarrel`, `scolded_superior`, `hit_someone` and `got_hit` leave `EventKind`,
`EventKind::ALL`, every rule that names them, the event label, the cue and
`EventKindDto`; `openapi.json` is regenerated. What the pruning design says
of a deleted kind (§4.1 there) holds for these four: a stored row reads as
no event, `prefer_events` ignores the name, `kinds` answers `422`.

`scolded_superior` goes with nothing in its place: `want_quarrel_superior`
and `hit_superior` cover a clash with someone above her, in both worlds.

### 4.3 Rules the new kinds inherit

Each new kind takes every rule of the kind it came from:

| Rule | Was | Now |
|---|---|---|
| `emotional` need `high`, ×2 | `quarrel` | the four `want_quarrel*` |
| follow-on to `irritable` | `quarrel`, `scolded_by_superior` | the four `want_quarrel*`, the three `scolded_by_*` |
| follow-on to `pondering_life` | `quarrel` | the four `want_quarrel*` |
| follow-on to `want_to_quit_job` | `scolded_by_superior` | `scolded_by_superior`, `scolded_by_client` |
| follow-on to `unwell` | `got_hit`, `got_bumped` | the three `got_hit_by_*`, `got_bumped` |
| hospital rule-out | `hit_someone`, `got_hit` | the three `hit_*`, the three `got_hit_by_*`, `want_quarrel_stranger`, `scolded_by_stranger` |
| `employed`: a third / 1 / 3 times | `scolded_by_superior`, `scolded_superior` | every `*_superior` and `*_client` kind |
| `prefer_events` (`mid` only) | `got_hit` | the three `got_hit_by_*` |

### 4.4 Tone

`speaks_emotionally` drops the four deleted kinds and gains the twelve new
ones and `got_bumped`. Nothing else in the emotional event message changes:
off unless `tones.emotional` is above 0.

### 4.5 `moody`

`PersonaTraits` gains `moody: Option<bool>`, read from `art_metadata.moody`
the way the tone draw reads it (`true`, `false`, anything else is unset).
Within its category, each of the thirteen conflict kinds of §4.1 weighs
three times as much for `true`, a third for `false`, and as written when
unset: the factor of `hygienic` and `sex_addict`. It multiplies with the
`employed` and needs factors. `got_bumped` is an accident and is not
weighed.

### 4.6 Docs and release

- `api-reference` and `life-events-needs` (both languages): the kind table,
  the emotional list, follow-ons, `employed`, `setting`, the place table,
  the `moody` key. A migration guide under `docs/migrating/`. A separate PR,
  after the code merges. Older specs and guides stay as written.
- Ships with the next release; the user decides when.

## 5. Downstream

A client that keeps its own catalog of kinds adds the twelve and drops the
four. Either deploy order is safe, as in the pruning design.

## 6. Calls made by the builder of this design

Open to correction:

- wire names, labels and cue wording (§4.1);
- place per target: stranger outdoor, superior and client indoor, the user
  neutral;
- `employed` weighs the client kinds as it weighs the superior ones;
- every new kind fits `fantasy` as well as `modern`;
- `moody` weighs all thirteen conflict kinds, those done to her included,
  and not `got_bumped`;
- `want_quarrel` has no intimacy gate.

## 7. Left to the builder

- test rewrites, among them the ones that lean on `quarrel` as an arbitrary
  kind;
- doc wording.
