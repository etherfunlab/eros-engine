# Ghost mechanics

[English](ghost-mechanics.md) · [中文](ghost-mechanics.zh.md)

The persona deciding **not** to reply this turn. By default the decision is deterministic and makes no LLM call. With the opt-in LLM PDE judge (`[tasks.pde_decision].filter_prompt`) configured, the judge proposes the turn's action instead; the scoring below stays on as the fallback, plus a hard-safety veto the judge can never override. The single mechanic that does the most work to make the chat feel like talking to a person who has their own state.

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

- High score = the persona is bored, fed up, or in a friction phase. Likely to ghost.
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

Score alone doesn't decide. Four rules run in priority order before the threshold check:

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
     ghost iff score > threshold
```

Implementation:

```rust
// Rules 1-3 live in their own fn: the LLM PDE path reuses them as a veto,
// without the score threshold (the judge decides ghost-worthiness itself).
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

The raised bar does not decay: the branch checks `hours_since_last_ghost.is_some()`, `last_ghost_at` is only ever set and never cleared, and the affinity row is 1:1 with a chat session — so once a session has ghosted at all, 0.85 is the threshold for the rest of that session (outside the 1-hour cooldown, where rule 3 forces a reply anyway).

## Worked examples

### Example 1: clear ghost

`intrigue=0.1, patience=0.1, tension=0.5`, message_count=50, no recent ghost.

```
score = (1−0.1)×0.4 + (1−0.1)×0.4 + 0.5×0.2
      = 0.36 + 0.36 + 0.10
      = 0.82
```

`0.82 > 0.65` → **Ghost**.

### Example 2: blocked by cooldown

Same affinity as above, but `last_ghost = 30 minutes ago`. Cooldown rule (rule 3) fires before threshold check → **Reply**.

### Example 3: high score, post-ghost protection

`intrigue=0.05, patience=0.05, tension=0.0`, last_ghost=2h ago. ghost_streak=1.

```
score = (1−0.05)×0.4 + (1−0.05)×0.4 + 0×0.2
      = 0.38 + 0.38 + 0
      = 0.76
```

The session has ghosted before (`last_ghost_at` is set) → threshold is `0.85`. `0.76 ≤ 0.85` → **Reply** (but a short, dry one — the affinity is still bad, the persona is just choosing to engage minimally rather than disappear).

### Example 4: nascent relationship

`intrigue=0, patience=0, tension=1.0`, message_count=5.

`score = (1)×0.4 + (1)×0.4 + 1×0.2 = 1.0` — would ghost in any other context. But message_count<10 (rule 1) → **Reply**. New relationships always get a reply, regardless of how unpleasant the user has been.

## Tuning intuition

If the persona ghosts too aggressively → raise base threshold (0.70+) or weight `tension` higher.
If the persona never ghosts → check that LLM affinity-evaluation is actually moving `intrigue` and `patience` down on bad turns. The defaults assume a working evaluator pushing those metrics around.

## Ghosting the engine imposes

While an offline life event of the persona is under way (`away_from_phone`, `busy`, `in_battle`, `napping`, the two gatherings, `having_sex`, `out_shopping` for a female persona, `taken_away` after a declined `bail_out`, or a stored separation, `taking_space`; see [the events route](api-reference.md#post-v2compsessionsession_idevents), [the arrest](life-events-needs.md#the-arrest) and [stored data of the ask for space](life-events-needs.md#where-the-choice-is-stored)), every 1:1 text turn of that persona, in any of her sessions, ghosts without the judge and without the score above. Nothing on this page applies to it: it does not count towards `ghost_streak`, does not set `last_ghost_at`, and does not raise the threshold for later turns. It ends with the same three frames as any ghost. Her night's sleep is not one of these: a message sent while she is asleep wakes her, and the turn takes the normal path ([`sleep` on the effects route](api-reference.md#get-v2compsessionsession_ideffects)).

- The user's row is marked ghosted like any other, but it carries no read receipt (`read_at` stays absent): no judge read it, and it still carries none after the persona explains.
- A text turn may still be answered on [goodwill](affinity-model.md#goodwill): while it is above `0`, a roll lets the turn through with a chance of `0.5 × goodwill`. That turn takes the normal path, judge and reply, and the reply may itself be a ghost; her offline event stays in her context, so she answers as someone who is busy. The decision audit records `goodwill_roll: "offline_reply"`.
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

Unlike the ghost the engine imposes, this one is her choice, so it is accounted as a PDE ghost is:

- The user's row is marked ghosted and carries a read receipt (`read_at` is stamped): she saw it and let it go.
- `record_ghost` counts it: `ghost_streak` and `total_ghosts` go up and `last_ghost_at` is set, so the cooldown, the no-third-in-a-row rule and the raised threshold apply after it, to the PDE's own ghosts as to this one. Its `ghost` event row's `context` is `{"cause": "goodwill"}`; a PDE ghost's is `{}`.
- No judge ran: the turn is the three ghost frames, with no `reasoning` and no `body_state` frame, and no decision row is written. Goodwill itself does not move.

The PDE's own ghost proposals are unchanged.

## What ghosting is not

- It's **not** an error response. The HTTP route still returns 200. Because the engine is SSE-streaming, a ghost turn ends with three frames and then closes the stream: `meta(action_type=ghost, model=null)` → `done(usage=null, generation_id=null)` → `final`. No `delta` frame is emitted and no chat model is called. The `reasoning` and `body_state` frames that can precede any turn's first `meta` precede this one too.
- It's **not** an LLM call gone wrong. With the default rule engine the decision is pure Rust and the LLM never gets asked. With the opt-in LLM PDE judge configured the judge proposes the action, but `ghost_permitted` still vetoes any ghost the hard-safety rules forbid, and the `ghosting` switch can force every ghost verdict back to `reply_text` — see [model-config.md](model-config.md). A turn that carries a user action is never ghosted: the verdict becomes `reply_text` and the refusal, if any, is played in the reply. Neither is a turn of a [date](activities.md): she is with the user, so a ghost verdict there becomes a reply too.
- It's **not** the only way a turn goes silent. A reply whose text resolves empty gets there by a different route: the model returned an empty completion, or `apply_output_regex` stripped an artifact-only reply to nothing (the fail-safe there was deliberately removed). That turn is persisted as an ordinary assistant reply row with empty content, surfaces as `done(ghost_fallback=true)` with `metadata.fallback_reason` of `empty_completion` or `regex_strip`, and does **not** touch `ghost_streak` / `total_ghosts` / `last_ghost_at` — the persona decided nothing; the reply just came back empty. One exception: a turn that promises a photo (`reply_text_image`) is **not** tagged, on either route. Its empty text half is an image-only reply — the trailing `image_request` is the payload the user actually receives — so it reports `ghost_fallback=false`, persists no `fallback_reason`, and is treated as a served reply (it *does* reset `ghost_streak`, like any other reply). A group turn is another: a member the director leaves out stays silent, and that touches none of the ghost counters (see [group-chat.md](group-chat.md#what-a-group-never-does)).
- It's **not** silent forever. `patience` is a derived endpoint (4.0): it recovers as soon as the judge reads a non-cold turn, and a high bond keeps it floored through absences; time-decay also softens `tension`. Eventually the persona will reply again to the next message.

## Source

- `crates/eros-engine-core/src/ghost.rs` — score + ghost_permitted + decide (12 unit tests)
- `crates/eros-engine-server/src/pipeline/stream.rs::run_stream` — the `ActionType::Ghost` arm: stamps the row and records the ghost, building no chat request
- `crates/eros-engine-store/src/affinity.rs::record_ghost` — persistence (increments streak, total_ghosts, last_ghost_at), plus a zero-delta `companion_affinity_events` row with `event_type='ghost'` and, when given, `context.cause`
- `crates/eros-engine-core/src/goodwill.rs` — `replies_offline` and `ghosts`, the two goodwill rolls on a text turn
- `crates/eros-engine-server/src/pipeline/stream.rs::run_stream` — the goodwill rolls ahead of the judge: the offline reply, and the goodwill ghost (`goodwill_ghost`, `owes_reply`, `record_goodwill_ghost`)
- `crates/eros-engine-server/src/pipeline/stream.rs::run_stream` — the offline branch ahead of the judge: marks the row ghosted, yields the ghost frames, and calls neither the judge nor `record_ghost`
- `crates/eros-engine-store/src/events.rs::EventRepo` — `current` (the event under way at a turn's own row), `unexplained_offline` (whether a ghosted stretch still awaits its explanation) and `unresolved_scare` (whether a false alarm told in the session still awaits its resolution)
- `crates/eros-engine-store/src/chat.rs::mark_user_message_ghosted` — sets `chat_messages.ghost_decision = true` on the user row, so replay can tell a ghost outcome from a still-generating turn
