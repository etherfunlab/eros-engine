# fkk on together actions, and five actions into the thrill group

## 1. Intent

Two changes to together actions.

1. Five general actions move into the thrill group: `toilet_together`,
   `smoke_weed_together`, `scuba_dive_together`, `surf_together`,
   `ski_together`. Weed's acceptance then reads both the `drug` habit key and
   the `risky` taste key.
2. A new key, `fkk`, on a together action. `fkk: true` makes the event it
   places an fkk event: the pair does it naked. The name comes from German
   Freikörperkultur, so the product is not read as erotic.

The naturism group stays as it is. Its actions are the designated naked
activities, with no orientation gate and the `naturism` taste roll. `fkk` on
any other together action changes only her reply and the picture; whether she
accepts is still the judge's call.

## 2. Goals, non-goals, anti-goals

Goals
- Any together action can be asked for naked, without a new `*_naked_together`
  variant per activity.
- Weed is gated by both the user's taste for risk and her drug habit.
- `sex_together` can combine `fkk` with `remain_clothing: true` for a
  half-undressed scene.

Non-goals
- No change to the naturism group's membership or rules.
- No new gate, roll or affinity cost for `fkk`. It does not change who accepts,
  except through what the judge reads.
- No new storage: no column, no table, no migration.

Anti-goals
- `fkk` must not leak the naturism group's rules (no orientation-free
  guarantee, no `naturism` taste roll, no chemistry-drop ending, no `emotional`
  tone) onto general or thrill actions.
- Chinese docs must not mix fkk with the naturism group: naturism is 天然,
  fkk is 天体.

## 3. Owner's rulings

- The thrill group gains `toilet_together`, `smoke_weed_together`,
  `scuba_dive_together`, `surf_together`, `ski_together`. Their naked
  counterparts (`free_dive_together`, `surf_naked_together`,
  `ski_naked_together`) stay naturism.
- Weed's acceptance reads `risky` and `drug` together.
- The key is named `fkk`.
- The naturism group stays; its actions **ignore `fkk` whatever its value**.
  `fkk: false` does not dress them, and neither value is an error.
- On every other together action, `fkk: true` changes only the reply and the
  picture; the judge still decides.
- How far `fkk` undresses depends on whether the action has a naturism
  counterpart (`EventKind::clothed_counterpart`). The naturism counterpart is
  the fully naked version, so an action that has one (jog, hike, ski, swim,
  scuba, surf, hot spring, yoga, horse riding, dance, massage) only gets
  **half undressed** with `fkk`. That is the same loose line as `sex_together`'s
  `fkk` + `remain_clothing: true` (§8). An action without one goes fully
  naked.
- **Half undressed takes a romance-compatible pair; fully naked does not.**
  Half undressed is more suggestive than naked, and it happens where people
  would not normally undress, so it rests on the pair's closeness and trust.
  Naked under fkk is naturism, not a romantic act, so it reads no
  orientation. The sauna's towel is loose only for a compatible pair for the
  same reason. This is one rule, not an inconsistency to fix.
- That gate is on the counterpart kinds only. A `sex_together` with `fkk` and
  `remain_clothing: true` is half undressed for any pair that gets it,
  including an incompatible pair that sent `ignore_orientation`: the bypass
  carries through.
- The half-undressed line is
  「{base}还穿在身上，没有脱掉，只是松开了，松垮地滑落、半挂着」. It locks the
  state and names no place on the body, so it holds for a bikini, trunks, a
  towel or yoga wear. The built-in composer prompt gains one sentence that
  turns it into a concrete state (§8).
- The half-undressed line goes over **what she actually wears then**: the
  usual chain picks the base (the judge's clothing, the request's outfit, the
  steward, the carried outfit), and the steward is still asked. The scene
  state stores the base alone, so the outfit is whole again when the event
  ends.
- `sex_together` × `remain_clothing`: only `fkk: true` with
  `remain_clothing: true` has an effect. Both stay dressed, more exposed, in a
  **new line** (clothes still on, loose and half slipped off, the way the
  sauna's loose towel reads), not the existing 「半裸」. Every other
  combination equals `remain_clothing` alone.
- Docs: the naturism group stays 「天然组」 in Chinese; fkk is 「天体」. English
  says "naturism group" and "fkk".
- Approach B (§9): `fkk` travels beside the action and stays out of the
  `UserAction` enum.

## 4. The thrill moves

`EventKind::together_group` puts `UsingToiletTogether`,
`SmokingWeedTogether`, `ScubaDivingTogether`, `SurfingTogether` and
`SkiingTogether` under `ActionGroup::Thrill`. Everything else follows from the
group, with no new code:

- A refusal drops bond (`refusal_lines`: thrill gives `[Bond]`). For toilet,
  weed, scuba and surf that replaces chemistry. Ski already dropped bond as an
  outdoor action.
- The `risky` taste roll applies (`pde::taste_of`): love accepts before the
  judge 2/3 of the time, dislike refuses 2/3 of the time.
- Weed: the `drug` habit roll is a rule and runs first
  (`refuses_give` via `consumed()`); the taste roll runs only when no rule
  refused (`stream.rs`, `refused_by_rule`). `drug: false` with
  `risky: dislike` lets 1/9 through to the judge.
- The rules that come before still come first: a machine's toilet is ruled
  out, and the period roll still covers scuba and surf.

`ski_together` stays in `OUTDOOR_ACTIONS`: `ski_naked_together`'s bond plus
chemistry refusal reads its clothed counterpart from that list. `is_wet`, the
swim ladder, the hold-back lists and the chemistry-drop list read kinds, so
they do not change.

One gate reads the group and has to change: `wardrobe::inherited` keeps an
asked-for outfit into a wet kind only when its group is `General`. It becomes
"wet and not naturism", so a swimsuit or towel she changed into still carries
into scuba and surf after the move. A test pins it.

## 5. The `fkk` key

### 5.1 Wire

`UserActionDto` gains `fkk: Option<bool>`. It is accepted on every together
action (`together_kind()` is `Some`, `custom_together` included) and answered
`422` on any other action whatever its value, the way a misplaced `style` is. On a naturism-group
action it is accepted and ignored.

### 5.2 Storage

The user row's `metadata.action` keeps it at the action's own level, and only
when true: `{"type":"jog_together","fkk":true}`. The stored action is the one
authoritative source; the event, the picture and the history read it from
there. An old image deserialises the action and ignores the unknown key, so a
rollback reads these rows. The async queue keeps the DTO, so a queued turn
carries it. Read-back returns the stored JSON, so reads show it with no extra
work.

### 5.3 The pointer

To reach the picture on later turns of the event, the row has to point at the
user's message. Today only nine kinds do (`points_at_the_user`). That becomes:
**every kind a user together action places points at the user's message.** The
story director's `user_pointing` list (its `told` is NULL for those kinds)
derives from the same predicate, so the user's text is never read as her
telling. Rows already written keep their NULL pointer; none of them can carry
`fkk`.

## 6. What `fkk: true` changes (general and thrill actions)

- **The judge and the reply.** `action_phrase` (behind `action_subject`, the
  judge's `[用户动作]`, and the history marker) names the action as the fkk
  version, so the judge decides on what is actually asked.
- **The event line.** The line her state reads (`prompt.rs`, e.g. 「和对方一起慢跑」)
  says how undressed the pair is for as long as the event runs.
- **The picture.** `[此刻穿着]` for an fkk event, by the kind:
  - **A kind with a naturism counterpart** (the eleven clothed kinds
    `clothed_counterpart` maps to, whatever their group), **from a
    romance-compatible pair**: the half-undressed line (§8), applied last, over
    whichever source dressed her: the swim ladder's suit, the hot spring's suit
    or towel, an outfit she kept into the water (`kept_in`), or, on a dry kind,
    the winner of the usual chain (`TurnFacts::worn`: the judge's clothing, the
    request's outfit, the steward, the carried outfit). `needs_steward` does
    not change. With no base at all it goes over 「衣服」. Where the base is
    already 「什么都没穿」 (the swim ladder at `SWIM_NAKED_CHEMISTRY`), it stays.
  - **The same kind from an incompatible pair:** `fkk` is ignored. The reply,
    the event line and the picture are those of the action without it.
  - **Any other kind:** 「什么都没穿」, over the sauna towel and anything else,
    for any pair.
  `water_clothing_for` already receives the placing message id; `fkk` is read
  from that message's action. Every picture path that dresses an event
  (`state_for_picture`, the proactive and group paths) applies the same rule.
- **The scene state** (branch `feat/scene-state`): a fully naked fkk event is
  stored as an engine-dressed event is. A half-undressed one stores the base
  alone, under the base's own source; the modifier is added when the line is
  read for a reply or a picture, while the event runs.

An accepted `ask_wear` on a turn of an fkk event dresses that turn as it does
over any event: she has changed into it, so neither the naked line nor the
half-undressed modifier applies on that turn.

Wording (model-facing, not user-facing): the action phrase and the event line
take a suffix: 「（天体，两人都不穿衣服）」 for a kind without a counterpart,
「（天体，衣服还穿着，只是松开、半挂在身上）」 for a kind with one (the same state
lock as the picture line, so the reply does not read it as naked).
`sex_together` takes no suffix: its fkk is a picture matter (§8). History rows
are worded with the current turn's compatibility. The dreaming scan renders
the plain action: memory keeps the activity, not the undress.

## 7. What `fkk` does not change

Group, refusal lines, the taste roll, every rule-out, the period roll, the
hold-back lists, the chemistry-drop ending, the `emotional` and `erotic` tone
gates, the story director's view of the kind (it sees a plain jog), durations,
`is_wet`. Her own asks that place a together kind (`bathe_together`,
`sleep_together`) carry no `fkk`.

`swim_together` with `fkk: true` skips the `naturism` taste roll that
`skinny_dip_together` takes, and gets less with it: half undressed, not
naked (§6). The fully naked version of a counterpart activity stays behind
the naturism group's rules.

## 8. `sex_together` × `remain_clothing`

| `fkk` | `remain_clothing` | Result |
|---|---|---|
| absent/false | any | `remain_clothing` alone, as today |
| true | `false` (default) | both naked, as today |
| true | `true` | **new line**, both sides |
| true | `{active, passive}` | the sides as given, as today |

The new line replaces 「穿着衣服」 for both sides in `prompt::intimacy`: her
`[此刻穿着]` and the `[亲密]` section's 对方穿着, for any pair (no compatibility
check here; §3). The same half-undressed line dresses an fkk event of a kind
with a naturism counterpart (§6), so it is a modifier over a base:

> 「{base}还穿在身上，没有脱掉，只是松开了，松垮地滑落、半挂着」

The base is 「衣服」 for `sex_together` and for a dry kind with nothing else to
go on; otherwise the swimsuit, towel or outfit she wears.

### 8.1 The composer

The line reaches a text model, not the image model, and the image model's own
prompt expander may rewrite it again. Degree words ("half", "mostly") do not
survive that: image models follow a named garment state and otherwise fall
back to fully dressed or fully naked. So `DEFAULT_COMPOSE_PROMPT` gains one
sentence beside the one for 「什么都没穿」: when `[此刻穿着]` or `[亲密]` says a
garment is still on but loosened and half hanging, write the concrete state
for that garment (a strap slipped off the shoulder, buttons undone and the
front open, a waistband pushed low), say it is still worn, and never write
only "half undressed", nor the garment fully on or fully off. The builder
words the sentence. A deployment with its own `filter_prompt` needs the same
sentence; the docs say so.

## 9. Approaches

- **A. A `fkk` field on every together variant.** Tightest typing. About 650
  match and construction sites change (unit variants become struct variants),
  `OUTDOOR_ACTIONS.contains(a)` stops working, nearly every test moves.
  Rejected: an order of magnitude more churn for a flag that only a few paths
  read.
- **B. `fkk` beside the action (chosen).** `UserAction` is untouched. One value
  carries the action and its `fkk` from the DTO through the queue,
  `Event::UserMessage` and the history, about 30 sites. Validation happens once
  at the DTO.
- **C. A column on `persona_events`.** A second copy of a fact the user's
  message already holds, plus a migration. Rejected.
- **D. Client-only, not stored.** Later turns of the event could not dress the
  picture. Rejected.

## 10. Left to the builder

- The Rust shape of B: a wrapper with `#[serde(flatten)]` over `UserAction`, or
  a sibling `fkk: bool` beside every `Option<UserAction>` that is carried. The
  stored JSON shape in §5.2 is fixed either way.
- Exact placement of the fkk suffix in `action_phrase` and the event line
  (nested parentheses in the history marker, etc.).
- Tests that pin group membership and the pointer.
- Docs: `docs/api-reference.md` / `.zh.md` (the key, the group lists),
  `docs/life-events-needs.md` / `.zh.md` where groups are listed, regenerated
  `openapi.json`, `docs/model-config.md` / `.zh.md` and the example config's
  composer notes (the half-undressed line and the sentence a custom composer
  prompt needs), and a short migrating guide (the five moved actions now drop
  bond on refusal and take the `risky` roll; the new key; the composer
  sentence). The `sex_together`
  part of fkk stays out of the GitHub release notes, as the passion group does.
- A web-side issue (Chinese): move the five actions in the client's grouping;
  an fkk toggle on together actions; the composer sentence of §8.1 for a
  deployment that sets its own composer prompt.

## 11. Open

Nothing.

## 12. Sequencing

The turn facts and the scene state are on `dev` (#627–#630), so this work
branches from `dev`. `TurnFacts` is where the turn's clothing is decided
(`engine_clothing`, `worn`); the half-undressed modifier is one more fact on
it, applied to the winner. No migration.
