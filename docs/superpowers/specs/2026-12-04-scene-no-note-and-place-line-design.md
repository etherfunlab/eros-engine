# The secretary's "no note" answer, and the place line in the picture prompts — Design

- **Date:** 2026-12-04
- **Status:** Approved
- **Type:** Engine change. No migration, no route, frame, field or config key.
  The built-in composer prompt gains text, so it changes for every deployment
  that uses it.
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-12-03-scene-director-and-secretary-design.md`.

## 1. Intent

Two loose ends of the scene director and the scene secretary:

- The shipped secretary prompt tells the model to write `不确定` when it
  cannot tell where she is. The engine stores that as a note like any other,
  so the next turn's director reads `[上次所在] 不确定（12 分钟前）` and her
  own messages carry `- 刚才所在：不确定`.
- The composer and the wardrobe steward receive a `[此刻所在]` section that
  no shipped prompt tells them how to use.

## 2. Goals, non-goals

- **Goals:**
  - give the secretary a way to say "nothing to note" that costs no extra
    call and is never read back as a place (§4.1);
  - tell the composer and the steward what `[此刻所在]` is (§4.2).
- **Non-goals:**
  - No "no answer" for the director: it still answers `now` every time.
  - No cleanup of notes already stored. A deployment that ran the old example
    prompt keeps any `不确定` note until a newer note replaces it.
  - No new status value and no migration.

## 3. Approaches

**The unsure secretary**

- **A — the engine reads `（无）` as "no note" (chosen).** The row is kept for
  audit and never read as a note; the previous note, with its true age, stays
  the newest, and the director decides the place itself. One call, as now.
- **B — prompt only: always commit.** Carry the last place forward, else guess
  from her local time. No engine change, but a guess is read next turn as
  where she was, and the director is told to keep a recent place.
- **C — answer nothing.** Ruled out: a blank answer is a failed attempt, so
  the chain calls every fallback model and ends `exhausted`.

**The place line**

- **A — the built-in composer prompt, the steward example and the
  custom-composer comment (chosen).** The way `[此刻状态]`, `[对方]` and
  `[亲密]` were added.
- **B — examples and comments only.** The built-in prompt stays as it is and
  the composer keeps receiving a section it was told nothing about.

## 4. Design

### 4.1 `（无）` from the secretary

- After the usual cleaning, a secretary answer that is exactly `（无）` or
  `(无)`, with or without a closing full stop, means "nothing to note". It is
  an answer: the chain stops there and no fallback model is called.
- The row is written as today (`role = 'secretary'`, the payload, the
  generation id) with `status = 'ok'` and an empty `scene`.
- Nothing reads it as a note: the note read and its index already skip an
  empty `scene`. The director's `[上次所在]`, the secretary's own, and the
  `- 刚才所在：…` line fall through to the newest earlier note, with that
  note's age; the 45-minute limit is counted from that note.
- The shipped secretary prompt's last line becomes:
  `都没有就按对话能确定的写,确定不了就只输出（无）。`

### 4.2 `[此刻所在]` in the prompts

- **Built-in composer prompt** (`DEFAULT_COMPOSE_PROMPT`). The paragraph that
  lists the sections gains: `A [此刻所在] section, when present, says where
  the character is right now.` After the `[此刻状态]` paragraph, a new one:
  `When a [此刻所在] section is present, set the picture there, over what the
  recent scene implies. Where it disagrees with [此刻状态], the state wins.`
- **Steward example prompt.** The opening sentence names 此刻所在 among what
  it reads, and the dressing line becomes
  `按 [此刻所在]、[此刻状态] 和 [此刻时间] 穿:在家、出门、睡前、运动各不一样;`
- **The comment for custom composer prompts** gains a sentence: with the scene
  director on, `[此刻所在]` says where she is; a custom prompt should set the
  picture there and let `[此刻状态]` win where the two disagree.
- Every copy is changed: `examples/model_config.d/` and
  `examples/model_config.toml`.

### 4.3 Docs and release

- `model-config` (both languages): the secretary's answer, the composer's
  sections, the steward's sections. `llm-audit`: an `ok` secretary row can
  have an empty `scene`. A short migrating note: a deployment with its own
  secretary prompt changes `不确定` to `（无）`; the built-in composer prompt
  changed. A separate PR, after the code merges.
- Ships with the next release; the user decides when.

## 5. Calls made by the builder of this design

Open to correction:

- the token is `（无）`, the one the payloads already use for an empty
  section, and `(无)` is accepted too;
- a no-note row is `ok` with `scene = ''`, not a third status: no migration,
  at the cost that a reader of the table tells it from a note by the empty
  `scene` alone (an erased row has `scene` and `payload` both `NULL`, an
  `exhausted` row has `scene` `NULL`);
- the place wins over the recent scene and loses to `[此刻状态]`: the state
  comes from the engine's events, the place is model output;
- the wording of the three prompt texts in §4.2 and the secretary line.

## 6. Left to the builder

- tests: a `（无）` answer makes one call, writes an `ok` row with an empty
  scene, and leaves the earlier note the one that is read;
- doc wording.
