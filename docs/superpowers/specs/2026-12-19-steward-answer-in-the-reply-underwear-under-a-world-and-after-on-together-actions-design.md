# The steward's answer in the reply of its turn, one reading of `underwear` under a world, and `after` on every together action

- **Builds on:** `2026-11-28-wardrobe-steward-design.md` (the steward; §1's rule is replaced for
  the steward by §3 here), `2026-12-04-turn-facts-and-scene-state-design.md` (`TurnFacts`, the
  clothing resolver of §4.5), `2026-12-07-together-turn-without-after-design.md` (the fallback
  for a missing `after`, kept), `2026-12-10-one-pass-over-the-worlds-the-nature-class-world-
  rules-four-give-items-and-two-life-events-design.md` §5.3 (`no_underwear`).
- **Ships as:** v3.1.4.

## 1. Intent

Three places where two readers of one fact disagree in a 1:1 turn, each read on a production
deployment over twelve days from 2026-12-08 (1,768 user turns, 192 pictures; code at `v3.1.3`).

**The steward's answer.** The wardrobe steward runs inside the picture task, beside the reply
stream, so the reply of a turn never reads what the steward dressed her in for that turn's
picture. Of 107 `reply_text_image` pictures the steward dressed, the reply had no outfit line on
72 and the previous outfit on 7; on 28 it carried the same line as the picture. Every fact that
sits on her outfit line (an accessory, a torn outfit, a half undress) inherits the gap. The
steward answered in 0.67 s at the median and 1.31 s at the 95th percentile.

**`underwear` under `no_underwear`.** A card with `no_underwear` among its worlds and
`underwear: love` gives the steward no leaning and the rule that nobody wears underwear, while
the reply prompt still says 你爱穿好看的内衣。 The steward reads the key through the world; the
reply's trait sentence reads the card directly.

**A together action without `after`.** The scene director answers `now` and `after`. The example
prompt tells it to write `after` only when an accepted action moves her somewhere else. Of 106
accepted together actions, 70 got no `after` and fell back to the turn without a scene of
`2026-12-07-together-turn-without-after-design.md`: the picture has no place section and the
reply reads the place from before the action as `刚才所在`.

## 2. Goals, non-goals, anti-goals

**Goals**

- On a `reply_text_image` turn the steward dresses, the reply's outfit line is the line the
  picture is composed from.
- One call to the steward per turn, as today, and the picture no later than today.
- The reply's trait sentence and the steward's `[穿衣倾向]` read `underwear` the same way.
- The example director prompt asks for `after` on every together action.

**Non-goals**

- The steward on a turn without a picture. It is still asked only for a picture about to be
  drawn.
- A group turn, a message she sends on her own, and a `reply_image` turn: the steward is asked
  inside the picture entrance as today.
- The reply and the picture of one turn knowing of each other's content beyond the outfit line.
- Any change to when the director is asked, to what it reads, or to the fallback for a missing
  `after`.
- The action roll's reading of `underwear` (`PersonaTraits.underwear`).
- Rendering every card key from one place. Only the key a world overrides is unified.

**Anti-goals**

- A second steward call in a turn, on any path but the rebuild after a task that panicked.
- A reply that waits on the steward without a limit.

## 3. Owner's rulings

- The steward spec's rule, *a task called in a turn feeds that turn's chat or that turn's
  picture, never both*, no longer binds the steward: its answer reaches the reply of the turn it
  is called in. What that spec set out to fix stands: the steward is a task of its own, asked
  only for a picture, and its outfit lapses after 45 minutes.
- The director is asked for `after` on every together action, by its prompt. The earlier ruling
  (*the fix is a fallback for a missing `after`, not a change to the director*) keeps its
  fallback, which is now the exception.
- Left as they are, with the reading behind each (§6).

## 4. Approaches

For the steward's answer:

- *A. Wait on the main flow.* **Chosen.** Start the steward where the composer task is started
  today, wait for it up to a limit before the reply request is built, and put the answer on the
  turn's facts. The reply builders and the picture entrance read the facts as they do now. The
  first delta of such a turn is later by the steward's call (0.67 s at the median), on about 6%
  of turns.
- *B. Wait inside the reply builders.* Pass the pending call into the three reply builders and
  await it where the outfit line is rendered, so the wait hides under the history read, the
  embedding call and recall. Saves a few hundred milliseconds of A's wait. It threads a pending
  task through three builders that every other entrance also calls.
- *C. Start the steward before the image describe and the input filter.* Hides the wait under
  those two on a turn that runs them. The steward then reads the user's text before the filter
  and no description of a sent picture, which `2026-12-04-turn-facts-and-scene-state-design.md`
  §4.4 gave it; and the deployment read ran neither on any turn.

## 5. Design

### 5.1 The steward's answer on the turn's facts

`TurnFacts` gains `steward`: what the steward concluded for this turn, when the turn has asked
it. `None` means not asked on the main flow.

On a `reply_text_image` turn where `facts.needs_steward(plan)` holds and `[tasks.pde_wardrobe]`
is set:

1. After the image describe and the input filter, where the composer task is spawned today, the
   turn spawns the steward (`wardrobe::dress`, with the same payload as today) under the guard
   that aborts it when the turn ends early.
2. The turn waits for it up to `STEWARD_WAIT`, 2 seconds.
3. **Answered in time** (a chain that gave no answer included): the conclusion goes onto
   `facts.steward`, and the composer task is spawned with those facts.
4. **Not in time:** the reply is built without it, as today. The pending call moves into the
   composer task, which awaits it and sets `facts.steward` on its own copy before the picture
   entrance runs.

A steward task or a composer task that panics leaves `facts.steward` unset, and the picture
entrance asks as it does today: for the composer task, in the inline rebuild that already
follows a failed join.

The picture entrance (`build_delegated_image_prompt_for`) uses `facts.steward` when it is set
and asks the steward itself only when it is not and `needs_steward` holds, which is every other
entrance and a `reply_image` turn. The audit row's `inputs.wardrobe`, the steward's failed
attempts ahead of the composer's, the scene state's outfit write and `clothing_source` are
unchanged.

`TurnFacts::reply_outfit` passes the steward's line to `dressed` where it passes `None` today.
The resolver's order is unchanged (the engine's clothing, the stored outfit under an accepted
accessory, the plan's, the steward's, an accepted `ask_wear`'s words), so what changes for the
reply is:

| Turn | Reply's outfit line in v3.1.3 | With this change |
|---|---|---|
| The steward dresses the picture, nothing carried | none | the steward's line |
| The steward dresses the picture, an outfit carried | the carried outfit | the steward's line |
| Accepted `ask_wear`, named style, steward on | the style's words | the steward's line |
| Accepted `ask_wear`, `favorite` or no style | none | the steward's line |
| Accepted accessory with no base | none | the steward's line and the accessory's phrase |
| Torn or half undressed over a steward line | over the carried outfit, or over 「衣服」 | over the steward's line |

A steward that gave no answer, or a blank one, leaves the reply as in v3.1.3. The emotional and
the focused builders read the same function.

The audit row records whether the steward's conclusion was on the facts the reply was built
from: `inputs.wardrobe.reply` is `true` when it was (beside `status: exhausted`, a chain that
gave no answer in time) and absent otherwise. It is the one reading of how often the wait runs
out.

### 5.2 `underwear` under a world

The reading the steward uses today (the card's `underwear` as `love` or `dislike`, absent with
`no_underwear` among her worlds) becomes one function in `prompt.rs`. `trait_sentences` and the
steward's `[穿衣倾向]` and audit read it. With `no_underwear` the reply prompt has neither
underwear sentence.

### 5.3 `after` on every together action

The example director prompt's `after` rule becomes:

```
  after:[用户动作] 是邀她一起做一件事时一律写——答应之后她在哪、在做什么,地方没变也要把正在做的事换成这件事;
    其他动作只在答应之后她会换地方时才写;其余情况留空字符串。写着"这次你不会答应"时留空。
```

No code changes: `chosen` already takes a written `after` on an accept. A deployment with its
own prompt adopts the sentence in its configuration. The reading to watch there is the share of
`used = "before"` among the director rows of accepted together actions, 66% in §1.

## 6. Read and left as they are

| What | Reading | Why it stays |
|---|---|---|
| An accepted `ask_wear` or accessory on a turn without a picture stores nothing | 7 accepted, all with a picture | the case did not occur |
| An accessory has no store of its own | 1 accepted | the standing ruling: it goes with the outfit |
| The image describe and the input filter run one after the other | no user picture, no rewrite | no turn would gain |
| The director's join can outlast the judge | later by more than 1 s on 36 of 1,713 turns | 2% of turns |
| The judge's schema requires `clothing` while the steward is on | `null` on 1,734 of 1,734 verdicts | nothing to save |
| The place is not stored before `final` on a turn without a scene | the next user message came before the secretary's row on 2 of 1,713 turns | §5.3 shrinks the case itself |
| The judge and the director read the user's text before the filter | no rewrite | by design |
| The card's appearance text reaches the picture model as written | not read | the standing ruling |
| Her own messages write no place; a group reply has fewer facts | not read | a place for her own message costs a call per message |

## 7. Tests

- A `reply_text_image` turn with the steward on: the reply prompt's `此刻的穿着` is the
  steward's answer, the picture row's `inputs.clothing` is the same string,
  `inputs.wardrobe.reply` is `true`, and the steward was called once.
- The same turn with a steward slower than `STEWARD_WAIT`: the reply prompt has the line it had
  in v3.1.3, the picture row has the steward's answer and no `reply` key, and the steward was
  called once.
- A steward chain without an answer: the reply as in v3.1.3, one chain.
- An accepted accessory with no base, and a torn turn, over a steward line: the reply's line and
  the picture's `[此刻穿着]` agree.
- A `reply_image` turn, a group picture and an event picture: unchanged.
- A turn that ends early (the reply request fails, the client leaves) aborts the steward.
- `no_underwear` with `underwear: love` and with `dislike`: no underwear sentence in the reply
  prompt, no leaning for the steward; without the world both read the key as today.

No assertion of an existing test is weakened.

## 8. Documents

In a pull request of their own, after the code:

- `architecture`, `model-config`, `llm-audit` and `byoc`, in both languages where both exist:
  where the steward's answer goes in its turn, the wait, `inputs.wardrobe.reply`;
- `prompt-traits`: `underwear` under `no_underwear`;
- `examples/model_config.toml`: the director's `after` rule (§5.3) and the steward block's
  comment;
- `docs/migrating/v3-1-4-…md`, English only: the reply of a picture turn now reads the steward's
  answer and its first delta can be later by up to `STEWARD_WAIT`; the audit key; the example
  director prompt's new rule for a deployment with its own prompt. Nothing downstream has to
  change.

## 9. Left to the builder

- Where `STEWARD_WAIT` lives and how the slow-steward test avoids a real two-second wait.
- Whether the picture entrance takes the conclusion from `facts.steward` by clone or by a
  parameter, and what `Dressed` needs for that.
- The name of the shared `underwear` function.

## 10. Decided by the user, and calls made in this design

Decided by the user: the steward's answer reaches the reply of its turn; the director is asked
for `after` on every together action, through the example prompt and a deployment's own; the
items of §6 stay.

Calls made here, open to change: approach A; `STEWARD_WAIT` of 2 seconds; a timed-out wait
falls back to v3.1.3's reply and never to a second call; the audit key `inputs.wardrobe.reply`;
the scope of §5.1 (a `reply_text_image` turn only); the shared function for `underwear` and the
action roll left on the card's key; the Chinese wording of §5.3.
