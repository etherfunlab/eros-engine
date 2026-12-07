# The composer's recent scene shows earlier pictures without their captions

## 1. Intent

The composer returns a `caption` with each picture: one line saying what the
picture shows. It is stored on the picture's row and read back into the
conversation as `（发送了一张图片：{caption}，画幅 {ratio}）`. The composer's
own `[最近场景]` is that same transcript, so it reads the captions of the
pictures before, and it often returns one of them as the caption of the new
picture. That caption then sits in the history again, as the newest one.

Read on a production deployment, 2026-11-27 to 2026-12-07: 237 pictures of
1:1 chat turns in 29 sessions.

| | pictures |
|---|---|
| `[最近场景]` holds an earlier caption | 175 |
| the new caption is one of them, word for word | 35 |
| the new caption is within 0.8 similarity of one | 25 |

- 55 of the 60 repeat the newest caption in the scene.
- By the number of earlier captions in the scene: 16 of 58 with one, 18 of 62
  with two, 26 of 55 with three or more.
- The longest run is 7 pictures in a row.
- For 58 of the 60 the picture the caption came from is found. The image
  prompt is close to that picture's on 11 (word overlap of 0.6 or more). On
  the other 47 it differs as much as two consecutive pictures usually do
  (median overlap 0.44).

The caption is not shown to the user. The judge, the reply and the next
composer read it.

## 2. Goals, non-goals, anti-goals

Goals
- The composer cannot return an earlier caption, because it reads none.
- The fix does not depend on a deployment's composer prompt.

Non-goals
- The `caption` contract, where it is stored, and how the judge and the reply
  read it are unchanged.
- No change to the built-in or the example composer prompt.
- Group pictures: their scene already shows an earlier picture as
  `（发了一张照片）`.
- The standalone compose route, whose `[最近场景]` is the request's `scene`.
- The edit and the video composers, which read the caption of the one picture
  they work on.
- No check on the caption the composer returns.

Anti-goals
- Cutting captions out of the rendered transcript text. A caption can hold any
  character; both forms are built from the rows.

## 3. Owner's ruling

The composer no longer reads the captions of earlier pictures. The judge and
the reply keep reading them.

## 4. Design

### 4.1 Who reads what

| reader | an earlier picture reads |
|---|---|
| the judge and the input filter | `（发送了一张图片：{caption}，画幅 {ratio}）`, as today |
| the scene director and the secretary (`[最近对话]`) | as today |
| the reaction task, a date's transcript | as today |
| the composer's `[最近场景]` on a 1:1 chat turn, a proactive message and an event's picture | `（发送了一张图片）` |
| the wardrobe steward's `[最近场景]` | as the composer's |
| the picture row's `inputs.recent_scene` | as the composer's |

`（发送了一张图片）` is what a row without a caption reads as today. The aspect
ratio goes with the caption.

### 4.2 How

`fold_transcript` builds both forms in its one pass over the rows; no read is
added. The judge's transcript keeps its name and its readers. The picture's
scene is the second form, and `TurnFacts::picture_scene` keeps its rule over
it: empty on a turn that accepts an `ask_wear`.

Where one transcript feeds both a picture and another reader, each gets its
own form.

### 4.3 What it costs

A request for another picture like the last one reaches the composer without
the last picture's caption. What it has is the user's and her words in the
scene, `[此刻状态]`, `[此刻所在]` or `[刚才所在]`, and `[此刻穿着]`.

Whether the pictures still follow the conversation is for the owner to look
at on a test deployment before the change is promoted. No test asserts it.

### 4.4 Reading the effect

`inputs.recent_scene` no longer holds captions, so the count is taken from the
rows: a picture's caption against the captions of the three pictures before it
in its session. On the same 237 pictures that count is 58 of 207: 33 word for
word, 25 within 0.8 similarity.

## 5. Approaches

- **A. One sentence in the composer prompt.** Keeps what the composer reads.
  How much it lowers the count on a small model is unknown, the count rises
  with the number of captions in view, and a deployment with its own prompt
  has to copy the sentence.
- **B. The composer reads no earlier captions (chosen).** Nothing is left to
  copy, whatever the prompt. It costs §4.3.
- **C. Do not store a caption that equals one in the scene.** The picture is
  left without a caption, and the 25 near copies pass.
- **D. Leave it.**

## 6. Left to the builder

- The shape of the second form on `JudgeTranscript`, and how
  `recent_transcript`'s callers ask for it.
- Tests: the fold gives both forms from the same rows; on a 1:1 picture turn
  the judge's payload holds the caption while the composer's, the steward's
  and `inputs.recent_scene` hold the bare line; the same for a proactive
  message's and an event's picture.
- Docs, in their own PR: `docs/model-config.md` and `.zh.md` (the composer's
  sections, and the `[最近对话]` row that calls it the transcript the composer
  reads), the example config's composer notes. No migrating guide: nothing
  downstream has to change.

## 7. Calls made here

Not rulings; each can be overturned.

- The steward reads the same scene as the composer, as it does today.
- The bare line drops the aspect ratio with the caption.

## 8. Sequencing

After the `sex_together` change has merged. The code PR into `dev`, then the
docs PR.
