# Migrating to v2.10.1: the picture of an accepted `ask_wear`

**Applies to:**
- deployments with their own composer `filter_prompt` or wardrobe steward `filter_prompt`;
- deployments that read `engine.chat_images_events`.

No migration, and nothing on the wire changes: no route, frame, field, action, card key or config key. On the turn where she accepts an `ask_wear`, the picture's two model calls no longer read the conversation from before the change, and the engine states what the picture is about. The picture then shows her in the outfit asked for; before, it sometimes showed the outfit from before, or the previous turn's action.
**Design:** [`2026-12-05-ask-wear-turn-picture-inputs-design.md`](../superpowers/specs/2026-12-05-ask-wear-turn-picture-inputs-design.md)

The other notes for this release are [`chat_reaction`](v2-10-1-chat-reaction.md), [the video prompt composer](v2-10-1-video-prompt-compose.md) and [the half undress of an fkk event](v2-10-1-fkk-half-undress.md).

The rules are in:
- [asking her to change](../life-events-needs.md#asking-her-to-change);
- [the wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) and [the composer](../model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns);
- [the picture's audit row](../llm-audit.md#enginechat_images_events).

## What changes without action

On the picture of an accepted `ask_wear`, and on no other picture:

- **`[最近场景]` is `（无）`**, in the composer's payload and in the wardrobe steward's. The section stays where it is; only its body changes. The eight rows it used to hold all predate the change of clothes. The judge, the scene director and the reply read the conversation as before.
- **`[此刻状态]` ends with one engine sentence**, `刚换上对方想看的这一身，正在给对方看`. With no event under way the section is that sentence alone, so the section is present on every such picture; with events under way the sentence follows their labels, joined by `；` as the labels are: `短途旅游；在坐火车；刚换上对方想看的这一身，正在给对方看`. The steward reads the composer's section as sent, so it reads the same sentence.
- **`[上次穿着]` is unchanged**, so a `topless` ask still keeps the lower half she had on.
- **Where she is** comes from `[此刻所在]` or `[刚才所在]` when the scene director is on. With it off, the composer sets the background of this one picture itself.

The built-in composer prompt and the shipped steward example are unchanged.

## A custom prompt

Nothing has to be added. A composer or steward `filter_prompt` that tells the model to take the picture's action from `[最近场景]` now finds `（无）` there on this picture, and reads what the picture shows from `[此刻状态]` and `[对方最新消息]`. The built-in composer prompt already says the picture must show `[此刻状态]`; a custom one should carry a line for that section, as [the composer's section](../model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns) says.

## Reading the audit

On such a row of `engine.chat_images_events`, `inputs.recent_scene` is the empty string and `inputs.current_state` carries the sentence. Every other row is as it was.

## Rolling back

Redeploy the previous image. Nothing is stored differently.
