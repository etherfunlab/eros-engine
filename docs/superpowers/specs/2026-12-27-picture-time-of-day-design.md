# The time of day in a generated picture

The reply, the wardrobe steward and the scene director read the persona's local time. The
image composer, which writes the picture prompt, does not, and most prompts written in her
night say nothing about the hour or the light, so the image model draws daylight.

## 1. One split of the day

`period_cn` is the only source of the day part, and every reader changes together: the
reply's `[now]`, `[此刻时间]` of the steward and of the scene director, and the picture.

| Local hour | Day part |
|---|---|
| 5–6 | 清晨 |
| 7–16 | 白天 |
| 17–18 | 傍晚 |
| 19–22 | 晚上 |
| 23–4 | 深夜 |

`晚上` is new: 21:05 read `傍晚`, which is dusk.

## 2. The composer's section

- `[此刻时段]` holds the day part alone, on the clock `[now]` uses for her (the card's
  `timezone`, else the user's, else Asia/Singapore). No digits: a clock time in the payload
  invites a clock in the picture.
- It sits after `[此刻所在]` / `[刚才所在]` and before `[对方]`.
- Every picture the chat pipeline composes has it: a chat turn, a group turn, an event
  message. The standalone compose endpoint has no clock and gets none. The image-edit
  composer gets none: an edit keeps the light of the picture it edits.
- The audit row's `inputs` records it as `day_part`.

## 3. What the composer does with it

The built-in prompt names the section and gets one paragraph:

- the day part decides the light: sky, daylight or darkness outdoors and through a window;
- a place with no view outside keeps its own light and gets no sky;
- another time of day wins when the partner asks for it or the scene being played is set in
  it. A time only mentioned earlier in the chat does not.

A deployment with its own composer prompt has to name the section itself.

## 4. The style preset

`STYLE_REALISTIC` goes in front of every realistic picture and said `soft natural lighting`,
which asks for daylight at any hour. It says `realistic ambient lighting`.

## 5. Approaches considered

- **The composer weaves it in (chosen).** It knows the scene, so a sauna gets no night sky.
- **The engine appends a lighting phrase to the final prompt.** Certain to arrive, but
  blind: it contradicts a windowless room or a daytime scene the user asked for.
- **A separate, finer split for pictures only.** The picture and the reply could then
  disagree about the same minute.
