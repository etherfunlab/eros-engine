# Migrating to v3.1.4: the steward's answer in the reply

**Applies to:**
- deployments that run the [wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) (`[tasks.pde_wardrobe]`);
- deployments that run the [scene director](../model-config.md#taskspde_scene--the-scene-director-opt-in) (`[tasks.pde_scene]`) with a prompt of their own;
- anyone who queries `engine.chat_images_events`;
- cards with `no_underwear` among their worlds and the `underwear` key set.

No migration, no wire change, and nothing a client has to do. Three places where two readers of one fact disagreed in a 1:1 turn now agree.

The other notes for this release are [fame](v3-1-4-fame.md).

**Design:** [`2026-12-19-steward-answer-in-the-reply-underwear-under-a-world-and-after-on-together-actions-design.md`](../superpowers/specs/2026-12-19-steward-answer-in-the-reply-underwear-under-a-world-and-after-on-together-actions-design.md)

## What changes on upgrade

### The reply of a picture turn reads the steward's answer

Before, the steward was asked inside the picture's own work, beside the reply stream, so the reply of a turn never read what the steward dressed her in for that turn's picture: her words could name no outfit, or the previous one, under a picture in a new one.

On a 1:1 turn that answers with text and a picture (`reply_text_image`), the steward is now asked ahead of the reply, and the turn waits for it up to 2 seconds. An answer inside the wait is the reply prompt's `- 此刻的穿着：…` line and the composer's `[此刻穿着]` alike, under an accessory, a torn outfit or a half undress as well. When the wait runs out, the reply is built as it was before and the same call goes on to dress the picture. The steward is asked once per picture either way, and the picture is no later than before.

What users will notice: on such a turn her reply can speak of what she has on in the picture, and its first text arrives later by the steward's call. A deployment that keeps the steward on a fast model keeps that short; the wait is capped at 2 seconds.

A picture without a text reply, a group turn's picture, an event message's and a message she sends on her own are asked for as before.

### `underwear` under `no_underwear`

A card with `no_underwear` among its worlds and `underwear` at `love` or `dislike` gave the steward no leaning while her reply prompt still said the key's sentence. The reply prompt now leaves the sentence out as well. The roll before the judge is as it was: in `no_underwear` the world refuses the two asks the key reads before any roll. Cards without `no_underwear` read the key as before.

### The example director prompt asks for `after` on every together action

The shipped example prompt for the scene director told it to write `after` only when accepting the user's action moves her somewhere else. An accepted together action in the same place then got no `after`, and its turn had no scene: the picture had no place section and the reply read the place from before the action as `刚才所在` ([the turn's scene](../model-config.md#taskspde_scene--the-scene-director-opt-in)). The example prompt's rule is now:

```
  after:[用户动作] 是邀她一起做一件事时一律写——答应之后她在哪、在做什么,地方没变也要把正在做的事换成这件事;
    其他动作只在答应之后她会换地方时才写;其余情况留空字符串。写着"这次你不会答应"时留空。
```

The engine's code is unchanged: it already takes a written `after` on an accept, and the turn without a scene remains for an answer that leaves `after` empty.

## Stored data

`engine.chat_images_events.inputs.wardrobe` gains one key, `reply`: `true` when the steward's conclusion was on the facts that turn's reply was built from, absent otherwise ([LLM audit](../llm-audit.md#enginechat_images_events)). A chain that gave no answer inside the wait has it beside `status: "exhausted"`. Rows written before the upgrade do not have it.

## Deployments

- **The steward.** Nothing to configure. To see how often the wait runs out, read the share of `chat_reply_text_image` rows with `inputs.wardrobe` that lack `inputs.wardrobe.reply`.
- **The director, with a prompt of your own.** Adopt the `after` rule above in your `filter_prompt`; a deployment that uses the example block gets it with the example. The reading to watch afterwards is the share of the director's rows in `engine.chat_scene_events` whose `payload.used` is `"before"` on turns that accept a together action ([LLM audit](../llm-audit.md#scene-director-and-secretary)): it falls as the director writes `after`.

### Rolling back

Run the previous image. The `reply` key on rows already written is ignored by it.

## Crate users

`pipeline` is the server binary's own; no public crate's API changes.
