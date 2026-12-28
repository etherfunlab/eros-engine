# A picture style in the user's own words

Issue #837.

## 1. Intent

A client lets a user describe a picture style ("watercolour, pale colours, paper grain") and
has no field to carry it. Pasted into the finished prompt it contradicts the preset sentence
the engine already put first.

Not goals: storing a style per conversation, which the client does; a free style on the
persona compose route.

## 2. Approaches

| | Trade-off |
|---|---|
| **A. An optional `style_text` that the composer reads** (the issue's proposal) | The composer turns the words into a style. Raw user text never reaches the picture model. |
| B. Put `style_text` in place of the preset sentence | Simpler, but the user's words go to the picture model unread. |

## 3. The field

`style_text`, optional, beside `style` on `ImageReplyParams` (1:1 stream and async, group,
proactive open), `EventImageParams` (events and life choices) and `ImageEditRequest`. It
travels with the queued parameters of an async turn.

- Whitespace runs, line breaks included, are folded to one space and the ends trimmed, so the
  text cannot open a section of its own in the composer's input. Empty after that is absent.
- More than 300 characters is `422`, checked where the aspect ratio is.
- Absent: every prompt is byte for byte today's.

## 4. What it does

1. The composer's `[风格]` holds the text instead of the preset key, on the chat path and on
   the edit path.
2. When the composer wrote a subject, the final prompt is appearance and subject, without the
   preset sentence.
3. When the composer produced nothing on the chat path, the text is ignored and the prompt
   falls back to the preset of `style`, as today. An edit has no fallback and still fails.

`docs/model-config.md` says that `[风格]` can hold text a user wrote, and that telling the
composer to take only medium, brushwork, light and colour from it is the deployment's prompt
to write. The built-in composer prompts get one sentence saying so.

## 5. Rollout

No migration. Additive on the wire.
