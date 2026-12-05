# The half undress of an fkk event: said once, to the reader it is for

## 1. Intent

An fkk event of a kind with a naturism counterpart, an `ask_wear` with `fkk`,
and a `sex_together` with `fkk` and `remain_clothing: true` leave clothes on
and half undone (spec 2026-12-05-fkk-and-thrill-moves-design.md §6, §8). The
engine words that state in four places of the reply's prompt and four of the
composer's payload, as a sentence that locks a rule
(「还穿在身上，没有脱掉，只是松开了，松垮地滑落、半挂着」), and three of the
four name no wearer.

Two things follow. Her reply recites the rule (「衣服只松不脱」). The picture
gives the partner a loose garment nobody named, and draws her own garment as
cloth hanging off her, its cut lost.

Each reader gets the state once, in the slot that owns it, as a description.

## 2. Goals, non-goals, anti-goals

Goals
- Her reply knows the user asked for fkk and knows what she has on, from one
  line each.
- The composer learns the half undress from her clothing line alone, and
  nothing in its payload undresses the partner.
- A half-undone garment keeps its cut in the picture.

Non-goals
- No change to who is half undressed, to the gate on a romance-compatible
  pair, to what is stored, or to the audit's `inputs.clothing` (the base
  alone).
- No change to the fully naked fkk wording 「（天体，两人都不穿衣服）」.
- No new audit key. A picture of a half undress is found through the `fkk` of
  the action that placed its event.

Anti-goals
- No sentence that tells the reply model what not to say. The reply stops
  reciting because the rule sentence is absent.
- The word 天体 must not reach the composer or the steward on a half undress:
  a composer prompt that lets `[此刻状态]` win over `[此刻穿着]` would draw
  the pair naked.

## 3. Owner's rulings

- In the picture, the half undress is hers alone. The engine writes nothing
  about what the partner wears; the composer dresses the partner for the
  activity.
- In the reply's prompt, the action marker, `[user_action]` and `正在经历`
  say only 「（天体）」; the state is said once, in `此刻的穿着`.
- The line is 「{base}，解开了一半」, for the reply's `此刻的穿着`, the
  composer's `[此刻穿着]`, and both sides of a `sex_together` with `fkk` and
  `remain_clothing: true` (her `[此刻穿着]` and `[亲密]`'s 对方穿着).

## 4. Approaches

- **A. One line per reader (chosen).** The suffix of a half undress differs by
  who reads it (§5); the clothing line carries the state.
- **B. Keep the four places, shorten the sentence.** Smallest change, and the
  repetition that makes the reply recite stays.
- **C. Drop 天体 from the reply too.** Nothing left to recite, and she no
  longer answers what the user asked for.

## 5. What each reader gets for a half undress

| Reader | Lines | Reads |
|---|---|---|
| The judge | `[用户动作]`, `[近期事件]` | 「（天体，衣服还穿着，只解开一半）」 |
| The reply | the action marker on user rows of its history, `[user_action]`, `正在经历` | 「（天体）」 |
| The composer and the steward | `[此刻状态]`, `[对方最新消息]` | no suffix: the plain action |
| Every transcript | the judge's transcript (the composer's and the steward's `[最近场景]`), the date transcript | no suffix |
| Her clothing | the reply's `此刻的穿着`, `[此刻穿着]`, `[亲密]` | 「{base}，解开了一半」 |

- The judge decides on what is asked, so it keeps a sentence; its wording
  follows the new line. (My call.)
- `half_undressed(base)` returns 「{base}，解开了一半」. `base` is chosen as
  today: 「衣服」 with nothing else to go on, 「什么都没穿」 left as it is.
- A fully naked undress reads 「（天体，两人都不穿衣服）」 for every reader, as
  today.
- The rule holds on every path that words an action or an event: the 1:1
  turn, the proactive message, the group reply, the date.

## 6. The composer prompt

The sentence of `DEFAULT_COMPOSE_PROMPT` about the half-hanging line becomes:

> When [此刻穿着] or [亲密] says a garment is half undone (解开了一半), that
> garment stays on, in place on the body, and stays recognisably the garment
> it is. Name it as given and, in place of the words "half undone", write one
> concrete way that kind of garment comes half undone: the ties of a bikini
> top left untied, a shirt unbuttoned halfway down, a zip pulled halfway, one
> strap off one shoulder. The line is about the person it is written for; it
> says nothing about what anyone else in the picture wears.

`examples/model_config.toml` describes the line in a comment; it follows. A
deployment whose own composer prompt quotes the old line replaces that
sentence.

## 7. Tests

- The reply's prompt on an accepted fkk yoga from a compatible pair holds
  「（天体）」 in the marker, `[user_action]` and `正在经历`, the clothing
  line once, and neither 「半挂」 nor 「没有脱掉」.
- The composer's payload on that turn, and on a later turn of the event, holds
  no 「天体」 in any section, and `[此刻穿着]` is the line over the base.
- The steward's payload on that turn holds no 「天体」.
- The judge's `[用户动作]` and `[近期事件]` hold the judge's sentence.
- A fully naked fkk event reads as before for the reply, the composer and the
  judge.
- `sex_together` with `fkk` and `remain_clothing: true` dresses both sides in
  「衣服，解开了一半」.
- The built-in composer prompt holds 「解开了一半」 and not the old line.

Tests that pin the old wording take the new one.

## 8. Docs

A separate pull request: the pages that quote the line (`api-reference`,
`model-config`, `llm-audit`, `life-events-needs`, both languages), and a
migrating note for v2.10.1 that names the composer-prompt sentence a
deployment replaces. The v2.9.5 notes stay as they are.

## 9. Left to the builder

How the three suffixes are told apart in code (a reader argument, or the
picture-side callers dropping a half undress before they word the line).
