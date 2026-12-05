# Migrating to v2.10.1: the half undress of an fkk event

**Applies to:**
- deployments with their own composer `filter_prompt`, each variant included;
- deployments with their own wardrobe steward or judge `filter_prompt` that quotes the fkk suffix;
- deployments that read `engine.chat_images_events`.

No migration, and nothing on the wire changes: no route, frame, field, action, card key or config key. A half undress (an fkk event of a kind with a naturism counterpart, an `ask_wear` with `fkk`, a `sex_together` with `fkk` and `remain_clothing: true`) is worded differently in what the models read. Each model is told once, in the line that owns it; before, the same rule sentence stood in four places of her reply's prompt and four of the composer's payload, her reply recited it, and the picture loosened a garment on the partner that nobody had named.
**Design:** [`2026-12-05-fkk-half-undress-wording-design.md`](../superpowers/specs/2026-12-05-fkk-half-undress-wording-design.md)

The other notes for this release are [the picture of an accepted `ask_wear`](v2-10-1-ask-wear-picture.md), [`chat_reaction`](v2-10-1-chat-reaction.md) and [the video prompt composer](v2-10-1-video-prompt-compose.md).

The rules are in:
- [fkk on the send route](../api-reference.md#post-compchatsession_idmessagestream);
- [the composer](../model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns);
- [the picture's audit row](../llm-audit.md#enginechat_images_events).

Who is half undressed, the pair it takes, what is stored and the fully naked wording `（天体，两人都不穿衣服）` are those of v2.9.5.

## What changes without action

| Who reads | Where | v2.9.5 | v2.10.1 |
|---|---|---|---|
| The judge | `[用户动作]`, `[近期事件]` | `（天体，衣服还穿着，只是松开、半挂在身上）` | `（天体，衣服还穿着，只解开一半）` |
| Her reply | the action marker on its history rows, `[user_action]`, `正在经历` | the same suffix | `（天体）` |
| The composer and the wardrobe steward | `[此刻状态]`, `[对方最新消息]` | the same suffix | no suffix: the plain action |
| A transcript | the judge's, which is a picture's `[最近场景]`; a date's | the same suffix | no suffix |
| Her clothing | her reply's `此刻的穿着`, `[此刻穿着]`, `[亲密]`'s 对方穿着 | `{base}还穿在身上，没有脱掉，只是松开了，松垮地滑落、半挂着` | `{base}，解开了一半` |

- **The picture is told of a half undress by her `[此刻穿着]` alone.** Nothing in the payload says what the partner wears, so the composer dresses the partner for the activity.
- **The word 天体 no longer reaches the composer or the steward on a half undress.** A composer prompt that lets `[此刻状态]` win over `[此刻穿着]` then has nothing in the state that reads as naked. The steward dresses her for the plain activity, and the line goes over its answer.
- **The built-in composer prompt** has a new paragraph for the line, below.

## A custom composer prompt

A `filter_prompt` that carries the v2.9.5 sentence for the half-hanging line quotes a line the engine no longer writes. Replace that sentence, in every variant, with the built-in's:

```text
When [此刻穿着] or [亲密] says a garment is half undone (解开了一半), that garment stays on, in place on the body, and stays recognisably the garment it is. Name it as given and, in place of the words "half undone", write one concrete way that kind of garment comes half undone: the ties of a bikini top left untied, a shirt unbuttoned halfway down, a zip pulled halfway, one strap off one shoulder. The line is about the person it is written for; it says nothing about what anyone else in the picture wears.
```

Until it is replaced the composer still reads `{base}，解开了一半` and has no instruction for it: the picture may show her fully dressed.

A steward or judge `filter_prompt` that quotes the old suffix has nothing to match: the steward reads no suffix on a half undress, and the judge reads the new one.

## Reading the database

On the picture of a half undress, `engine.chat_images_events.inputs.current_state` holds the plain label, and `inputs.clothing` the base, as before. The row no longer says she was half undressed. A query that found these pictures by `天体` in `current_state` now finds only the fully naked ones; a half undress is read from `fkk` on the `metadata.action` of the user message the event points at.

## Rolling back

Redeploy the previous image; there is nothing to undo in the database. A deployment that replaced its composer sentence puts the v2.9.5 one back with it.
