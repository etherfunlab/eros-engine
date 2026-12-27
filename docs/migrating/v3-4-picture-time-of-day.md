# Migrating to v3.4: the time of day in a generated picture

**Applies to:**
- deployments with their own composer prompt (`[tasks.chat_image_prompt_compose]` with a `filter_prompt`): one more section to name;
- anything that matches on the engine's day-part words, or on the text of the realistic style preset.

A deployment on the built-in composer prompt has nothing to change.

The other notes for this release: [several messages answered by one reply](v3-4-async-burst-merge.md), [groups of 64](v3-4-groups-of-64.md), [internet cafes and card 1.7.6](v3-4-internet-cafe-and-card-1-7-6.md), [the withheld picture](v3-4-withheld-picture.md), [the old judge contract removed](v3-4-legacy-judge-removed.md), [the migration baseline](v3-4-migration-baseline.md).

**Design:** [`2026-12-27-picture-time-of-day-design.md`](../superpowers/specs/2026-12-27-picture-time-of-day-design.md)

## What changes without touching anything

No migration, no configuration key, no switch, no API change.

- **The image composer is told her part of the day**, in a `[此刻时段]` section, on every picture of a chat turn, a group turn and an event message. The built-in prompt lets it decide the light ([the section](../model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns)).
- **The day is split differently**, for the reply's `[now]`, the wardrobe steward, the scene director and the picture alike:

  | Her hour | Before | Now |
  |---|---|---|
  | 5–6 | `清晨` | `清晨` |
  | 7 | `清晨` | `白天` |
  | 8–16 | `白天` | `白天` |
  | 17 | `白天` | `傍晚` |
  | 18 | `傍晚` | `傍晚` |
  | 19–22 | `傍晚` | `晚上` |
  | 23–4 | `深夜` | `深夜` |

- **The realistic style preset** says `realistic ambient lighting` where it said `soft natural lighting`. The preset leads the final prompt of every realistic picture, the standalone compose and image-edit endpoints' included.
- **`inputs.day_part`** is a new key on the `engine.chat_images_events` rows of the chat pipeline's pictures.

## If you have your own composer prompt

Add the section to it. Without a line the model reads `[此刻时段]` but is told nothing about it. The built-in prompt's paragraph:

> When a [此刻时段] section is present, let it decide the light: 清晨 is early morning, 白天 is daytime, 傍晚 is dusk, 晚上 is evening after dark, 深夜 is the middle of the night. Outdoors, or where a window shows the outside, draw the sky and the daylight or darkness of that part of the day, and light the picture with what would be lit then. In a place with no view outside, use the light of the place itself and draw no sky. Another time of day wins when the partner's latest message asks for it or the scene being played is set in it; a time only mentioned earlier in the chat does not.

Check the rest of the prompt for a fixed light too ("soft natural light", "daylight"): it would work against the section at night.

If your steward or scene-director prompt names the day parts, add `晚上`.

## Rollback

Redeploy the earlier version. Rows with `day_part` stay readable; nothing else was stored.
