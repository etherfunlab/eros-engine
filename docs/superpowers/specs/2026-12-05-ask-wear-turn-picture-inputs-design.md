# The picture of an accepted `ask_wear` turn reads nothing from before the change

## 1. Intent

On the turn where she accepts an `ask_wear`, the picture shows her in the
outfit asked for. Today it sometimes shows the outfit from before, or the
previous turn's action with a second person in it.

The cause is in what the picture's two model calls read on that turn.
`[最近场景]` is the eight rows before the driving message, so every row in it
predates the change. The wardrobe steward reads it next to
`[对方想让她换上]`, and the composer decides what the picture shows from it
whenever the user's row is only the action sentence.

## 2. Goals, non-goals

Goals
- On an accepted `ask_wear` turn the steward's line is the asked outfit, and
  the composer draws her in it, showing it.
- The fix does not depend on a deployment's own steward or composer prompt.

Non-goals
- No change to the reply prompt, the judge, the scene director's
  `[最近对话]`, or the turn after.
- No change to any other picture turn: `photo`, `ask_strip`, a together
  action, a forced image, an event's picture.
- No change to the default steward prompt or the built-in composer prompt.
- An appearance text that describes an outfit still reaches the final prompt
  through the prepended appearance. That is a separate path.

## 3. Owner's rulings

- On this turn both the steward and the composer lose `[最近场景]`, and the
  engine states what the picture is about in `[此刻状态]`.

## 4. Design

The turn in question is the one whose `TurnFacts.asked` is set: the user's
action is `ask_wear` and the plan accepts it.

### 4.1 `[最近场景]`

On that turn the steward's payload and the composer's payload carry
`[最近场景]` as `（无）`. Both sections stay in place, in their usual
position; only the body changes. The transcript itself is untouched and is
still what the judge and the scene director read.

`[上次穿着]` is unchanged, so a topless ask still keeps the lower half she
had on.

### 4.2 `[此刻状态]`

On that turn `[此刻状态]` ends with one engine sentence:

```
刚换上对方想看的这一身，正在给对方看
```

- With no event under way the section is that sentence alone, so the section
  is present on every such turn.
- With events under way the sentence follows their labels, joined by `；` as
  the labels are: `短途旅游；在坐火车；刚换上对方想看的这一身，正在给对方看`.
- The foreground's `fkk` note stays out of the section on this turn, as it
  does today.

The steward reads the composer's `[此刻状态]` verbatim, so it reads the same
sentence.

### 4.3 Where she is

The place comes from `[此刻所在]` or `[刚才所在]` when the scene director is
configured. Without it the composer sets the background itself on this turn.

### 4.4 The audit row

`chat_images_events.inputs.recent_scene` is empty on such a row, and the
state input carries the sentence.

## 5. Approaches

1. **Cut `[最近场景]` for both calls and state the picture in
   `[此刻状态]`.** Picked. Nothing from before the change is left in either
   payload, so the result does not rest on how a model weighs two sections.
   Cost: without the scene director the background of this one picture is the
   composer's choice.
2. Cut it for the steward only and keep it for the composer, with the same
   state sentence. Keeps the place and mood, and keeps the previous turn's
   action in the composer's input.
3. Leave the inputs and state the precedence in the default prompts and the
   migration notes. Deployments with their own prompts must edit them, and
   the outcome is a model's compliance.

The issue also asks to replay the accepted rows to measure the rate. Not
done: eight rows give no rate, and approach 1 removes the input instead of
tuning against it.

## 6. Left to the builder

- Where the empty scene and the sentence are produced. `TurnFacts` already
  carries `asked` and `doing` and is what both picture entrances read.
- Tests: on an accepted `ask_wear` turn the steward payload and the composer
  payload carry `[最近场景]\n（无）` and the sentence; on every other turn
  both payloads are byte-identical to today's.

## 7. Sequencing

One code PR with this spec. The docs (the `ask_wear` page and the 2.10.1
migration note) go in the release's docs PR.
