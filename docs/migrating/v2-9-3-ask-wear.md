# Migrating to v2.9.3: asking her to change clothes

**Applies to:**
- clients that list the action types, or that treat an event's `message_id` as her message;
- deployments with the wardrobe steward on (one prompt line);
- every deployment, for three changes that hold before any client sends the new action (below);
- deployments that read `engine.chat_images_events`;
- crate users who match on `UserAction`, name `TogetherGroup`, or call `ImageComposeEventRepo::last_worn` or build `LastWorn`.

No migration, no config key, no route, frame, event kind or card key. One action type, `ask_wear`, with an optional `style` and, for `custom`, a `name`. The rows of five together kinds now point at the user's message that asked, so the event routes return a `message_id` for them. Each picture's audit `inputs` may gain one key, `wear`, and the steward's audit object one key, `asked`.
**Design:** [`2026-12-01-ask-wear-design.md`](../superpowers/specs/2026-12-01-ask-wear-design.md), [`2026-12-04-ask-wear-more-styles-design.md`](../superpowers/specs/2026-12-04-ask-wear-more-styles-design.md)

The other notes for this release are [the scene director and the scene secretary](v2-9-3-scene-director.md) and [conflict events by target](v2-9-3-conflict-events.md).

The rules are in:
- [asking her to change](../life-events-needs.md#asking-her-to-change) and [when she changed first](../life-events-needs.md#when-she-changed-first);
- [the wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in);
- [the send route](../api-reference.md#post-compchatsession_idmessagestream) and [the picture's audit row](../llm-audit.md#enginechat_images_events).

## What users will notice

- **Little, until a client sends `ask_wear`.** Three things change underneath (below): five event kinds gain a `message_id`, a reply prompt makes one more read with the steward off, and the story director stops reading a dance's asking message as her telling.
- **They can ask her to change.** Into one of twenty-nine styles (loungewear, pajamas, a maid outfit, a swimsuit, a hanfu, a towel, a qipao…), into an outfit in their own words, or into whatever she likes. She decides, as with any ask. Underwear and a towel are naturism to her, lingerie and sexy pajamas need a romance-compatible pair, and topless is a thrill; a card's `naturism` and `risky` keys apply.
- **When she agrees, her picture shows her in it.** With the wardrobe steward on, the steward writes what exactly she has on; without it, the style's own words do, and for `favorite` or no style the judge's clothing. A swimsuit follows the swim ladder, and a towel is the sauna's.
- **Her replies know what she changed into.** For up to 45 minutes after that picture, until a newer one, her replies carry it as her outfit, with the steward on or off.
- **She keeps it on in the water.** A swimsuit or a towel she changed into stays on through a swim, a scuba dive, a surf, a hot spring or a sauna the user starts in that time, for the whole event; a bathrobe through a hot spring or a sauna.

## Clients

1. **The action.** `{"type": "ask_wear", "style": "maid"}`, `{"type": "ask_wear", "style": "custom", "name": "白衬衫配百褶裙"}`, or `{"type": "ask_wear"}`. `style` is one of `home`, `casual`, `sportswear`, `work_uniform`, `underwear`, `lingerie`, `swimsuit`, `formal`, `gown`, `military`, `favorite`, `folk`, `summer`, `winter`, `maid`, `kimono`, `qipao`, `hawaiian`, `towel`, `bathrobe`, `topless`, `pajamas`, `sexy_pajamas`, `hanfu`, `court_dress`, `yuppie`, `gentleman`, `jk_uniform`, `jersey`, or `custom` with a `name` of 1–32 characters after trimming, with no line break or control character. `underwear` and `towel` are in the naturism group, `lingerie` and `sexy_pajamas` in passion, `topless` in thrill, the rest and no style in general; a client that labels mature content can label those five.
2. **The 422s.** A style is checked against the action's own list: a style name that is only a dance style is unknown on `ask_wear`, and one that is only a wear style is unknown on a dance action; `folk` (民族舞 on a dance, 民族服装 on `ask_wear`) and `custom` are valid on both. An unknown style, `custom` without a `name`, a `name` with any other style or none, a `name` out of bounds, and an `ask_wear` sent with a non-blank `outfit` are refused before the stream, `422 unprocessable` with `user_message` `动作无效`.
3. **A picture turn.** An accepted `ask_wear` with `image` in the request, on a deployment with the composer, is `reply_text_image`, framed as an accepted `ask_dancing` is. A refused one, or one without image capability, is text.
4. **History.** The history routes return `style` and `name` as sent, the name in plain text.
5. **`message_id` on five more event kinds.** A `swimming_together`, `scuba_diving_together`, `surfing_together`, `hot_spring_together` or `sauna_together` row placed from this release on carries the user's message that asked in `message_id`, where it carried `null`; rows placed before keep `null`. If you treat an event's `message_id` as her message, exclude these five kinds as you exclude `custom_together`, the two dances and a user's `having_sex_together`. A draw that names such a row's `event_key` returns it with `message: null`.
6. Nothing else changes: the routes, the frames and the other fields are as they were.

## Deployments

Nothing to run: no migration and no config key. Deploy the image as for any release.

- **The steward prompt line.** With `[tasks.pde_wardrobe]` on, the steward's payload on the picture of an accepted `ask_wear` gains a section after `[上次穿着]`, `[对方想让她换上]`: the style's words, `她最喜欢的那身衣服` for `favorite`, `她自己挑的一身` without a style, or `上空：上身什么都不穿，下半身保持 [上次穿着] 的样子` for `topless`. Add a line for it to your `filter_prompt`; the shipped example's is `有 [对方想让她换上] 时,对方请她换上那一身:照着换,用她自己的方式穿;写着上空就只脱上身,下半身照 [上次穿着];`. Without it the steward still receives the section, but is told nothing about it. A `swimsuit` (for a female or male persona) and a `towel` never call the steward.
- **With the steward off, each reply prompt now makes one read.** A reply prompt with no clothing of its own reads her last picture in `engine.chat_images_events` once, where it read nothing, so that a picture of an accepted `ask_wear` is carried; the index `0091` added serves it. A failed read is warned and carries nothing. Each picture of a swim, scuba dive, surf, hot spring or sauna together a user's action placed makes one more read of the same kind, at the message that placed it. Until a client sends `ask_wear`, no picture has `inputs.wear`, so no prompt and no picture changes.
- **The story director no longer reads a user-pointing row's message as her telling.** A row that points at the user's message that asked reaches the director's life events without a narration. That covers the five kinds above and `dancing_together`, whose rows have pointed at the user's message since v2.9.1 and were read as her telling until now: existing dance rows lose that narration on the next story run.
- **Cost.** An accepted `ask_wear` is a picture turn: one composer call, and a picture for your image vendor. With the steward on, every style but a ladder-dressed `swimsuit` and `towel` also calls the steward.
- **Audit.** The picture of an accepted `ask_wear` records the style as `inputs.wear` (`none` without a style), and an inherited picture in the water records the kept style; `clothing_source` `engine` now also covers the ask's swimsuit, towel, words and `topless` line, and an inherited outfit. With the steward asked, `inputs.wardrobe.asked` is the `[对方想让她换上]` section as sent. A query that reads `inputs` key by key needs no change.

### Rolling back

Redeploy the previous image; there is nothing to undo in the database. On the previous image:

- **A stored `ask_wear` does not parse**, as any action type the image does not know: the history routes drop the action from the row, the prompts read the message without its action, and a turn queued through the async route whose parameters carry one is driven as a plain turn, without any of its parameters, with a warning. A client that sends `ask_wear` is refused.
- **The five wet kinds' rows this release placed point at the user's message**, and the previous image reads that message as her telling: the story director reads the user's words that asked as her narration of the event, and a draw that names such a row's `event_key` returns the user's message as the event's `message`. The event routes return the `message_id` either way. For `dancing_together` rows only the story director's half reverts: the previous image's story director reads their asking message as her telling again, while its draw route already returns `message: null` for a dance.
- **No outfit is carried or kept by style.** The previous image ignores `inputs.wear`: a picture an accepted `ask_wear` dressed is carried only when the steward dressed it and the steward is on, a picture whose slot the ask left empty is skipped by the read, and a wet together event is dressed by the swim ladder or the towel again. The keys stay on their rows.

## Crate users

- `eros_engine_core::events::TogetherGroup` is renamed `ActionGroup`; its variants (`General`, `Nude`, `Thrill`, `Sex`) are unchanged. `EventKind::together_group()` and `UserAction::together_group()` return it; the latter is `None` for an `ask_wear`, which places no kind.
- `eros_engine_core::types::UserAction` gains `AskWear { style: Option<WearStyle>, name: Option<String> }`, serialised as `{"type": "ask_wear"}` plus each key that is set; an exhaustive `match` adds the arm. `UserAction::ask_wear()` builds the style-less one, `UserAction::wear()` returns an `ask_wear`'s style and name, and `UserAction::group()` is an action's group: the kind's for a together action, the style's for an `ask_wear` (general without a style), `None` for any other action. `speaks_emotionally()`, `refusal_lines()`, `pde::taste_roll` and `pde::romance_ruled_out` read it for `ask_wear`.
- `eros_engine_core::types::WearStyle`: the twenty-nine styles and `Custom`, with `ALL`, `as_str`, `parse`, `zh` (`None` for `Custom`), `group` and `kept_in(kind)`; `types::wear_words(style, name)` gives an ask's words, a custom name quoted.
- `eros_engine_store::image_events::ImageComposeEventRepo::last_worn` takes `now: Option<DateTime<Utc>>`: `Some(now)` stands in for the turn's moment when the turn answers no message or the id matches no row, as before; `None` gives no such fallback, so a missing message reads no row. Pass `Some(now)` to keep the previous behaviour. The read also returns a row whose clothing slot is empty when it has `inputs.wear`, with `clothing` `""`. `LastWorn` gains `wear: Option<String>`; a struct literal adds the field.
- `eros_engine_store::events::points_at_the_user` is true for `SwimmingTogether`, `ScubaDivingTogether`, `SurfingTogether`, `HotSpringTogether` and `SaunaTogether` too, so `EventRepo::place_together_in_tx` points their rows at the user's message.
- `eros_engine_store::story::StoryRepo::life_events` returns `told: None` for a row of a kind `points_at_the_user` names.
