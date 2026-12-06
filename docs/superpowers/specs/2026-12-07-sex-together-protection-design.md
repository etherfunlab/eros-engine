# `sex_together` without protection: the `protection` field, and how `risky` and `is_virgin` take it

## 1. Intent

A `sex_together` says whether it is with protection. Asked without, how she
takes it depends on who the card says she is: a persona who loves risk agrees
more easily, a virgin less easily, and a persona who is both is taken as one
who is neither.

Today no card key bears on whether a `sex_together` is accepted: the passion
group is outside the taste roll, and `is_virgin` is read by the life events,
the swimsuit and the `erotic` tone alone.

## 2. Goals, non-goals, anti-goals

Goals
- The user can ask for sex without protection, and the judge and her reply
  know that is what was asked.
- `risky` and `is_virgin` move how often she agrees to it, by the steps the
  taste roll already has.

Non-goals
- No change to a `sex_together` with protection: its JSON, its prompt lines
  and how it is decided stay as they are.
- No change to `pregnancy_scare`, which keeps following any sex event as it
  does today.
- No new picture input: `[亲密]` and `[此刻穿着]` are unchanged. The composer
  and the steward meet the new words only where they already read the
  action's phrase (§7).
- No change to her own ask (an accepted `sleep_together` choice): its row is
  with protection, the defaults.
- No new card key and no new card version.

Anti-goals
- No line that tells the judge how her keys lean. `risky` and `is_virgin`
  reach no prompt, as today.
- A persona with `risky: love` and `is_virgin: true` must not be rolled at
  all: she goes to the judge exactly as a persona with neither key does.

## 3. Owner's rulings

- The field is `protection` on `sex_together`, `true` (with) by default.
- Asked without protection: `risky: love` raises her acceptance,
  `is_virgin: true` lowers it, and the two together are read as neither.
- The `[用户动作]` line says the ask is without protection, so the judge and
  the reply read it.
- `is_virgin` is the card's value alone, as the `erotic` tone reads it (spec
  2026-11-27-erotic-tone-design.md). Her first time does not end it.

## 4. Approaches

- **A. The taste roll reads it (chosen).** For a `sex_together` without
  protection, `taste_of` returns one taste folded from the two keys (§6).
  Everything after that is the taste roll's as it stands (spec
  2026-11-28-dance-styles-design.md §7): its place after the rule-outs, the
  outcome at the end of `[用户动作]`, what a refusal costs.
- **B. A roll of its own beside the taste roll.** The same outcomes, and a
  second copy of the order and the wiring in the turn.
- **C. Give the judge the two keys and let it weigh them.** The judge answers
  accept or refuse; it cannot be asked to be one step more willing, and
  nothing would hold the cancel rule.

## 5. The field

`SexTogether` gains `protection: bool`. Absent it reads `true`, and `true` is
not serialised, so the plain action stays `{"type":"sex_together"}` and every
stored row parses as with protection. `UserAction::sex_together()` is with
protection.

`{"type":"sex_together","protection":false}` is the ask without. The user
row's `metadata.action` stores it as sent, and the history routes return it as
sent. The OpenAPI schema follows.

## 6. The roll

With protection no key is read: the action is decided as today.

Without, the two keys fold into one taste, which `taste_roll` reads as it
reads any other:

| `risky` | `is_virgin` | read as | before the judge |
|---|---|---|---|
| `love` | `false` | love | accepts two times in three |
| `love` | `true` | neutral | nothing: the judge decides |
| `neutral` | `false` | neutral | nothing: the judge decides |
| `neutral` | `true` | dislike | refuses two times in three |
| `dislike` | `false` | dislike | refuses two times in three |
| `dislike` | `true` | dislike | refuses two times in three |

- `risky: dislike` lowers her acceptance as `is_virgin` does, and the two do
  not add up: one step down is the furthest it goes. (My call.)
- The roll comes after the rules that refuse before the judge, as the taste
  roll does: a pair that is not romance-compatible without
  `ignore_orientation`, and her period's roll. A persona who loves risk is
  still refused by those.
- A refusal by the roll costs what any refusal of the action costs: chemistry,
  or bond and chemistry for a named act. (My call, the taste roll's rule.)
- An acceptance by the roll is an accepted `sex_together` in every respect:
  the event, the picture, the `erotic` moment.
- The rest of each roll and the neutral rows go to the judge, which reads the
  line of §7 and decides on it. A persona with neither key may therefore be
  answered differently without protection than with.

## 7. Wording

`action_phrase` of a `sex_together` without protection:

- 「想和你上床，不戴套」
- named: 「想和你上床，不戴套：「{n}」」

Every reader of the phrase gets it: the judge's `[用户动作]`, the reply's
`[user_action]`, the action marker on the user row in later history, the
transcripts, and with them the composer's and the steward's `[最近场景]` and
`[对方最新消息]`. An fkk suffix follows it as it follows the plain phrase.
(The words, and one phrase for every reader, are my call.)

With protection the phrase is as today; nothing says a condom is used.

The event's label (`和对方上床`) is unchanged: after the asked turn, the fact
lives in the marker on the user's row.

## 8. Tests

- The field: the plain action serialises without the key; `protection: false`
  round-trips; a stored action without the key parses as with protection.
- `taste_roll` on a `sex_together` without protection gives the six rows of
  §6 on both sides of each threshold; with protection it gives `None` for
  every row.
- The order: a pair that is not romance-compatible is refused by its rule
  whatever `risky` says, and `ignore_orientation` lets the roll run.
- A turn: `risky: love` without protection is accepted on a roll below the
  threshold where the judge refused; `is_virgin: true` is refused on a roll
  above it and the refusal drops chemistry.
- The prompt: `[用户动作]`, `[user_action]` and the marker carry 「不戴套」
  without protection and read as today with it; the outcome suffix follows
  the phrase.
- `action_phrase_covers_every_action` and the action lists take the new shape.

## 9. Docs

A separate pull request: `api-reference` and `life-events-needs` in both
languages (the action's fields, what she loves and dislikes, the `risky` and
`is_virgin` rows), and the same two rows of the current character page. No
migrating note: the change is additive.

## 10. Left to the builder

How the fold is written in `taste_of`, and the names of the serde helpers for
a `true` default.
