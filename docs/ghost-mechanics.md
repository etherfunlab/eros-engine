# Ghost mechanics

[English](ghost-mechanics.md) · [中文](ghost-mechanics.zh.md)

The persona deciding **not** to reply this turn. The single mechanic that does the most work to make the chat feel like talking to a person who has their own state.

By default the engine decides, and no model is asked. She goes silent for one of three reasons, tried in this order: [an offline event](#ghosting-the-engine-imposes) keeps her from her phone, [low goodwill](#ghosting-on-goodwill) makes her let a message go, or the score below says she has had enough and [a roll](#the-roll) agrees. The third is off until the deployment gives it a chance.

[`[tasks.pde_decision] mode`](model-config.md#taskspde_decision--opt-in-llm-pde-judge) says what the score is worth. Under `"decisions"`, the default, it only qualifies a turn for the roll, and the LLM judge has no say in silence. Under `"legacy"` a configured judge proposes silence itself and the score is its fallback; without a judge the score decides alone.

## Why ghosting matters

Most LLM chat UIs reply to everything. This trains users to write low-effort messages — there's no consequence. eros-engine's persona has finite patience and finite curiosity, modelled in the affinity vector, and turns silent when both are low. That silence does two things at once:

1. Pushes the user to put more in (real conversation, not stenography to the bot).
2. Makes the relationship feel non-trivial — you can be ghosted, which means you can also earn replies.

## The score

```
ghost_score = (1 − intrigue) × 0.4
            + (1 − patience) × 0.4
            + tension       × 0.2
```

- High score = the persona is bored, fed up, or in a friction phase.
- Score is in `[0, 1]`.
- `intrigue` and `tension` are read no lower than `0`: an axis below zero counts as `0`.

`intrigue` and `patience` carry equal weight (0.4 each); `tension` is a smaller modifier (0.2). Implementation:

```rust
// crates/eros-engine-core/src/ghost.rs
pub fn score(a: &Affinity) -> f64 {
    (1.0 - a.intrigue.max(0.0)) * 0.4 + (1.0 - a.patience) * 0.4 + a.tension.max(0.0) * 0.2
}
```

## Four protection layers

Score alone doesn't qualify a turn. Four rules run in priority order:

```
1. message_count < 10            → never ghost
                                    (relationship still nascent)

2. ghost_streak ≥ 2              → never ghost a third time in a row
                                    (two consecutive are allowed; the
                                     third is what reads as "she's gone")

3. last_ghost < 1h ago           → cooldown
                                    (if I just ghosted you, give it a beat)

4. otherwise:
     base threshold     = 0.65
     if this session has ever ghosted:
       threshold = 0.85          (bar stays raised for the rest
                                  of the session)
     the turn qualifies iff score > threshold
```

Implementation:

```rust
// Rules 1-3 live in their own fn: a goodwill ghost and the `legacy` judge are
// held to them without the score threshold.
pub fn ghost_permitted(a: &Affinity, s: GhostSignals) -> bool {
    if s.message_count < 10 { return false; }
    if a.ghost_streak >= 2 { return false; }
    if matches!(s.hours_since_last_ghost, Some(h) if h < 1.0) { return false; }
    true
}

pub fn decide(a: &Affinity, s: GhostSignals) -> GhostDecision {
    if !ghost_permitted(a, s) { return GhostDecision::Reply; }
    let threshold = if s.hours_since_last_ghost.is_some() { 0.85 } else { 0.65 };
    if score(a) > threshold {
        GhostDecision::Ghost
    } else {
        GhostDecision::Reply
    }
}
```

`decide` answers `Ghost` for a turn that qualifies. Under `decisions` that turn goes to [the roll](#the-roll); under `legacy`, where the rule engine decides, it is the ghost.

The raised bar does not decay: the branch checks `hours_since_last_ghost.is_some()`, `last_ghost_at` is only ever set and never cleared, and the affinity row is 1:1 with a chat session — so once a session has ghosted at all, 0.85 is the threshold for the rest of that session (outside the 1-hour cooldown, where rule 3 forces a reply anyway).

## The roll

Under `mode = "decisions"` a turn that qualifies is rolled once against `ghost_chance` on `[tasks.pde_decision]`, a number from `0.0` to `1.0`: she stays silent with that probability. **The default is `0.0`: the engine never goes silent on the score.** At `1.0` every turn that qualifies is a ghost. The roll does not depend on a judge prompt, and a turn it leaves unanswered asks the judge nothing.

Only a turn that meets every condition is rolled:

- it carries no user action and no `image.force = true`;
- the `ghosting` switch is on and the turn is not part of a [date](activities.md);
- she owes no reply, as for [a goodwill ghost](#ghosting-on-goodwill);
- goodwill did not just carry it past [the ghost the engine imposes](#ghosting-the-engine-imposes);
- the score qualifies: [the four layers](#four-protection-layers) end in `Ghost`.

**A new relationship qualifies as soon as rule 1 stops protecting it**, once ten of the user's messages precede the turn. `message_count` is the number of the user's messages before the turn's own, so the first turn that can qualify is the user's eleventh message. Its `intrigue` is `0`, and `patience` rests at 0.2436 (the middle level over an empty bond line):

```
score = (1−0)×0.4 + (1−0.2436)×0.4 + 0×0.2
      = 0.4 + 0.3026 + 0
      = 0.7026
```

`0.7026 > 0.65`. With `ghost_chance` above `0` she can therefore go silent on a user she has only just met, until `intrigue` or `patience` rises. Set the chance with that in mind.

What a score that qualifies leads to:

| `mode` | With a judge prompt | Without one |
|---|---|---|
| `"decisions"` | The roll | The roll |
| `"legacy"` | Nothing by itself: the judge proposes, `ghost_permitted` can veto it, and the score decides only when the judge's call fails | Silence, every time |

A deployment without a judge therefore does not go silent on the score under `decisions` at the default; `ghost_chance = 1.0` gives it the certainty `legacy` has. `legacy` does not read `ghost_chance`.

The kinds of silence differ in what they write:

| Ghost | Read receipt (`read_at`) | Ghost counters | Row in `companion_decision_events` |
|---|---|---|---|
| [Offline](#ghosting-the-engine-imposes) | No | Not touched | None |
| [Goodwill](#ghosting-on-goodwill) | Yes | Counted, cause `goodwill` | None |
| The score roll | Yes | Counted | `status = 'not_asked'`, `action = 'ghost'`, with `ghost_chance` and `ghost_roll` in `inputs` |
| `legacy` with a judge | Yes | Counted | The judge's row |
| `legacy` without a judge | No | Counted | None |

A turn that was rolled and answered carries `ghost_chance` and `ghost_roll: "reply"` on its row too ([llm-audit.md](llm-audit.md#pde-judge-payload)).

## Worked examples

### Example 1: clear ghost

`intrigue=0.1, patience=0.1, tension=0.5`, message_count=50, no recent ghost.

```
score = (1−0.1)×0.4 + (1−0.1)×0.4 + 0.5×0.2
      = 0.36 + 0.36 + 0.10
      = 0.82
```

`0.82 > 0.65` → the turn **qualifies**. Under `decisions` it is rolled: with `ghost_chance = 0.3` she stays silent three times in ten, and at the default she replies. Under `legacy` without a judge it is a ghost.

### Example 2: blocked by cooldown

Same affinity as above, but `last_ghost = 30 minutes ago`. Cooldown rule (rule 3) fires before threshold check → does not qualify, no roll → **Reply**.

### Example 3: high score, post-ghost protection

`intrigue=0.05, patience=0.05, tension=0.0`, last_ghost=2h ago. ghost_streak=1.

```
score = (1−0.05)×0.4 + (1−0.05)×0.4 + 0×0.2
      = 0.38 + 0.38 + 0
      = 0.76
```

The session has ghosted before (`last_ghost_at` is set) → threshold is `0.85`. `0.76 ≤ 0.85` → does not qualify, no roll → **Reply** (but a short, dry one — the affinity is still bad, the persona is just choosing to engage minimally rather than disappear).

### Example 4: nascent relationship

`intrigue=0, patience=0, tension=1.0`, message_count=5.

`score = (1)×0.4 + (1)×0.4 + 1×0.2 = 1.0` — would qualify in any other context. But message_count<10 (rule 1) → **Reply**. The score never silences the first messages of a relationship, regardless of how unpleasant the user has been.

## Tuning intuition

Under `decisions`:

- If the persona ghosts too often on the score → lower `ghost_chance`.
- If the persona never ghosts on the score → check that `ghost_chance` is above `0`, then that LLM affinity-evaluation is actually moving `patience` down on bad turns and `intrigue` at the closes of the bond [window](affinity-model.md#windows) that follow them. The defaults assume a working evaluator pushing those metrics around.
- If it is mostly new relationships that are ghosted → their resting score qualifies ([above](#the-roll)); lower `ghost_chance`.

`legacy` does not read `ghost_chance`. If the persona ghosts too often there → set `ghosting = false`, or move to `decisions`.

Under either mode `ghosting = false` stops every ghost on this page, the offline and goodwill ghosts included. The thresholds and the weights are constants in `ghost.rs`.

## Ghosting the engine imposes

While an offline life event of the persona is under way (`away_from_phone`, `busy`, `in_battle`, `napping`, the two gatherings, `having_sex`, `out_shopping` for a female persona, `taken_away` after a declined `bail_out`, or a stored separation, `taking_space`; see [the events route](api-reference.md#post-v2compsessionsession_idevents), [the arrest](life-events-needs.md#the-arrest) and [stored data of the ask for space](life-events-needs.md#where-the-choice-is-stored)), every 1:1 text turn of that persona, in any of her sessions, ghosts without the judge and without the score above. Nothing on this page applies to it: it does not count towards `ghost_streak`, does not set `last_ghost_at`, and does not raise the threshold for later turns. It ends with the same three frames as any ghost. Her night's sleep is not one of these: a message sent while she is asleep wakes her, and the turn takes the normal path ([`sleep` on the effects route](api-reference.md#get-v2compsessionsession_ideffects)).

- The user's row is marked ghosted like any other, but it carries no read receipt (`read_at` stays absent): she has not seen it, and it still carries none after the persona explains.
- A text turn may still be answered on [goodwill](affinity-model.md#goodwill): while it is above `0`, a roll lets the turn through with a chance of `0.5 × goodwill`. That turn takes the normal path and is not rolled for silence on the score; only a `legacy` judge, or the rule engine in its place, can still ghost it. Her offline event stays in her context, so she answers as someone who is busy. Its row in the decision audit records `goodwill_roll: "offline_reply"`.
- A turn that carries a user action is the exception. An action (a give, a tip, a kiss) is interaction in person, which needs no phone, so the turn takes the normal path and is answered. So is a turn with `image.force = true`: a forced image turn is always `reply_image`.
- An offline kind is drawn only where a ghost is allowed. With the `ghosting` switch ([model-config.md](model-config.md)) off (`ghosting = false`) none is drawn, and one already under way no longer silences turns, so the companion never goes silent. In a session with fewer than 10 user messages, the floor `ghost_permitted` enforces (rule 1 above), none is drawn either. A caller that does not want them leaves them out of `kinds` on the events route.
- `busy`, `in_battle` and a female persona's `out_shopping` are announced in a message at intimacy rung 2 and up; the announcement does not end the silence, and it does not count as the explanation.

When the stretch is over, the persona explains it in her next message in a session where she ghosted: a reply, an `/open` greeting or an event message. The explanation names what kept her away: she had a nap, or she was busy, in the thick of a hard fight, shopping, at a gathering of her brothers or sisters, having sex, or not looking at her phone, and only now sees what was sent. After a stored separation, she marks the return in the session of that choice even if the user wrote nothing during it; in her other sessions it is marked only where messages were ghosted, as for any offline stretch. After she has written a message with text there, that is done; an image-only reply does not count.

## Ghosting on goodwill

While a session's [goodwill](affinity-model.md#goodwill) is below `0`, a 1:1 text turn may ghost before the judge, without the score above: with a chance of `0.3 × (−goodwill)`, drawn by the engine. Only a turn that meets every condition is rolled:

- it carries no user action and no `image.force = true`;
- the `ghosting` switch is on and the turn is not part of a [date](activities.md);
- she owes no reply: the turn does not answer her pending ask (a typed answer to a life choice), and is not one meant to speak of an offline stretch, the end of a separation, a false alarm, or a date that just ended;
- goodwill did not just carry it past the ghost the engine imposes ([above](#ghosting-the-engine-imposes));
- `ghost_permitted` passes: rules 1–3 of the [protection layers](#four-protection-layers) bind it.

Unlike the ghost the engine imposes, this one is her choice, so it is accounted as a ghost on the score is:

- The user's row is marked ghosted and carries a read receipt (`read_at` is stamped): she saw it and let it go.
- `record_ghost` counts it: `ghost_streak` and `total_ghosts` go up and `last_ghost_at` is set, so the cooldown, the no-third-in-a-row rule and the raised threshold apply after it, to ghosts on the score as to this one. Its `ghost` event row's `context` is `{"cause": "goodwill"}`; any other ghost's is `{}`.
- No judge ran: the turn is the three ghost frames, with no `reasoning` and no `body_state` frame, and no decision row is written. Goodwill itself does not move.

It comes ahead of the score: a turn is rolled against `ghost_chance` only when this ghost let it through.

## What ghosting is not

- It's **not** an error response. The HTTP route still returns 200. Because the engine is SSE-streaming, a ghost turn ends with three frames and then closes the stream: `meta(action_type=ghost, model=null)` → `done(usage=null, generation_id=null)` → `final`. No `delta` frame is emitted and no chat model is called. A ghost on the score can have a `body_state` frame ahead of them, and one a `legacy` judge proposed `reasoning` frames too.
- It's **not** an LLM call gone wrong. Under `decisions` the decision is pure Rust and no LLM is asked, with a judge configured or without. Under `legacy` a configured judge proposes the action, but `ghost_permitted` still vetoes any ghost the hard-safety rules forbid. Under both, the `ghosting` switch turns every ghost back into a reply — see [model-config.md](model-config.md#fields). A turn that carries a user action is never ghosted: it is not rolled, a `legacy` verdict of `ghost` becomes `reply_text`, and the refusal, if any, is played in the reply. Neither is a turn of a [date](activities.md): she is with the user.
- It's **not** the only way a turn goes silent. A reply whose text resolves empty gets there by a different route: the model returned an empty completion, or `apply_output_regex` stripped an artifact-only reply to nothing (the fail-safe there was deliberately removed). That turn is persisted as an ordinary assistant reply row with empty content, surfaces as `done(ghost_fallback=true)` with `metadata.fallback_reason` of `empty_completion` or `regex_strip`, and does **not** touch `ghost_streak` / `total_ghosts` / `last_ghost_at` — the persona decided nothing; the reply just came back empty. One exception: a turn that promises a photo (`reply_text_image`) is **not** tagged, on either route. Its empty text half is an image-only reply — the trailing `image_request` is the payload the user actually receives — so it reports `ghost_fallback=false`, persists no `fallback_reason`, and is treated as a served reply (it *does* reset `ghost_streak`, like any other reply). A group turn is another: a member the director leaves out stays silent, and that touches none of the ghost counters (see [group-chat.md](group-chat.md#what-a-group-never-does)).
- It's **not** silent forever. `patience` is a derived endpoint (4.0): it recovers as soon as the judge reads a non-cold turn, and a high bond keeps it floored through absences; time-decay also softens `tension`. Eventually the persona will reply again to the next message.

## Source

- `crates/eros-engine-core/src/ghost.rs` — score + ghost_permitted + decide
- `crates/eros-engine-server/src/pipeline/stream.rs::run_stream` — the `ActionType::Ghost` arm: stamps the row and records the ghost, building no chat request
- `crates/eros-engine-store/src/affinity.rs::record_ghost` — persistence (increments streak, total_ghosts, last_ghost_at), plus a zero-delta `companion_affinity_events` row with `event_type='ghost'` and, when given, `context.cause`
- `crates/eros-engine-core/src/goodwill.rs` — `replies_offline` and `ghosts`, the two goodwill rolls on a text turn
- `crates/eros-engine-server/src/pipeline/stream.rs` — `score_ghost`, the roll against `ghost_chance`, and `with_ghost_roll`, what the audit row keeps of it
- `crates/eros-engine-server/src/pipeline/stream.rs::run_stream` — the goodwill rolls ahead of the judge: the offline reply, and the goodwill ghost (`goodwill_ghost`, `owes_reply`, `record_goodwill_ghost`)
- `crates/eros-engine-server/src/pipeline/stream.rs::run_stream` — the offline branch ahead of the judge: marks the row ghosted, yields the ghost frames, and calls neither the judge nor `record_ghost`
- `crates/eros-engine-store/src/events.rs::EventRepo` — `current` (the event under way at a turn's own row), `unexplained_offline` (whether a ghosted stretch still awaits its explanation) and `unresolved_scare` (whether a false alarm told in the session still awaits its resolution)
- `crates/eros-engine-store/src/chat.rs::mark_user_message_ghosted` — sets `chat_messages.ghost_decision = true` on the user row, so replay can tell a ghost outcome from a still-generating turn
