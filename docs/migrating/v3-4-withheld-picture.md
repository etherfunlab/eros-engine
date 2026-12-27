# Migrating to v3.4: a flag for a picture that was not asked for

**Applies to:**
- deployments with `[tasks.chat_image_prompt_compose]` whose client omits the `image` block on some turns: the judge is now called on those turns;
- clients that validate `meta` frames or history entries against a closed schema: one more optional key.

A deployment without the composer task has nothing to change, and a client that always sends `image` sees no difference.

The other notes for this release: [several messages answered by one reply](v3-4-async-burst-merge.md), [groups of 64](v3-4-groups-of-64.md), [internet cafes and card 1.7.6](v3-4-internet-cafe-and-card-1-7-6.md), [the time of day in pictures](v3-4-picture-time-of-day.md), [the old judge contract removed](v3-4-legacy-judge-removed.md), [the migration baseline](v3-4-migration-baseline.md).

**Design:** [`2026-12-27-withheld-picture-flag-design.md`](../superpowers/specs/2026-12-27-withheld-picture-flag-design.md)

## What changes without touching anything

No migration, no configuration key, no request parameter.

- **The `image` block no longer decides whether a picture can be ruled on.** With the composer task configured, the judge reads `本轮可发图=是` on every turn and is asked about a picture on every ordinary one. The group director reads the same.
- **An ordinary turn without the block now calls the judge**, and its reply waits for that call. Before, it made none.
- **A picture ruled on without the block is withheld.** The reply is still text and nothing is composed, as before, and it now carries `image_withheld: true` on its `meta` frames and on its rows in both history routes ([a withheld picture](../api-reference.md#a-withheld-picture)). So does an accepted `photo` or other action that comes with a picture.
- **`[近期图片]` counts a withheld picture as one sent**, so the judge spaces them as it spaces real ones.

## Choosing what a client does

| It wants | It |
|---|---|
| the prompt, to draw now or to keep | sends `image` and reads `image_request` |
| no prompt, but to tell its user there would have been a picture | omits `image` and reads `image_withheld` |
| neither | omits `image` and ignores the flag |

## If you want no judge call on ordinary turns

Leave `[tasks.chat_image_prompt_compose]` out. The deployment then has no pictures and no flag.

## Rollback

Redeploy the earlier version. Rows with `metadata.image_withheld` stay readable and the key is ignored.
