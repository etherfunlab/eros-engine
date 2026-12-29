# Migrating to v3.4.2: her asks, a style in the user's words, the World system's reads

**Applies to:** every deployment. Run migration `0112` before the new image starts. The client work is short: one action to stop sending, and one change for a client that shows whole World Town threads.

**Before the engine is upgraded, the client must stop sending `quarrel_together`.** The new version answers it with `422`.

**Design:** [her asks and the two together actions](../superpowers/specs/2026-12-29-angry-sex-unprotected-ask-and-two-together-actions-design.md), [`style_text`](../superpowers/specs/2026-12-29-image-style-text-design.md), [the World system](../superpowers/specs/2026-12-29-world-system-reads-replies-and-round-limits-design.md)

## What a client changes

| | Before | Now |
|---|---|---|
| `quarrel_together` | a general together action | `422` |
| the event kind `quarreling_together` | in the enums | gone |
| `streak_together` | a naturism action | a [thrill action](../life-events-needs.md#together-action-groups) |
| a post's `comments` on `GET /world/town/{user_id}/feed` | the whole thread | the 20 newest; `comment_count` says how many there are |
| a town thread longer than that | in the feed | `GET /world/town/{user_id}/posts/{post_id}/comments`, paged |

- If you group the actions in your own interface, move `streak_together` to the thrill group.
- A client that shows a post's comments without paging keeps working and shows the newest 20.

## What changes without touching anything

- **The streak.** She still wears nothing for it. The card's `risky` key decides it instead of `naturism`, a refusal lowers bond one tier instead of chemistry, the pair's orientation no longer matters, `fkk` does nothing on it, and it reaches the story director.
- **Her ask to bed has two more forms.** For a pair one step closer it is [without protection](../life-events-needs.md#her-ask-without-protection); when she is upset it can be [out of temper](../life-events-needs.md#out-of-temper). Both are the same `sleep_together` on the wire, answered on the same route. No response says which one it is, and a client needs no change.
- **World rounds run side by side**, and the stories have a sweeper of their own, so a slow director round no longer holds up the others. The number of calls per owner and per character is the same; up to five director rounds and eight story rounds can be in flight at once on one instance.
- **The town's two calls** read the newest 20 comments of a thread, and have 300 seconds each where they had no limit.
- **A post's author replies knowing the user**: her relationship with them, up to three things they told her, their limits, the trip or illness she is in, and her card's way of speaking. See [what the town prompts receive](../world-system.md#what-the-town-prompts-receive).

## What is new to use

- **`style_text`**: the picture's style in the user's own words, up to 300 characters, on every request that takes an `image` with a `style`, and on the image edit. See the [API reference](../api-reference.md#post-compchatsession_idmessagestream).
- **[Two reads](../api-reference.md#world-reads)**: a character's story events, `GET /world/{user_id}/stories`, and the meetings of the characters, `GET /world/{user_id}/meetings`.
- **`world_advancing`** on [`GET /world/{user_id}/roster`](../api-reference.md#world-roster): whether the world between the characters is moving on for this user.

## Configuration

Every key is optional, and none has to be set.

| Key | Where | Default | What it does |
|---|---|---|---|
| `active_window_hours` | `[tasks.world_director]` | unset | Director rounds only for owners active inside the window. Unset, every enrolled owner gets them, as before |
| `thread_comments` | `[tasks.world_comment]`, `[tasks.world_reply]` | `20` | How many of a thread's newest comments the call reads, 1 to 100 |
| `timeout_secs` | the two directors | `100` | May now be as high as `899`: each round has a claim to itself |
| `timeout_secs` | `[tasks.world_comment]`, `[tasks.world_reply]` | `300` | The town's calls had no limit |

A `thread_comments` out of range refuses to boot. See [Deadlines](../model-config.md#deadlines).

## If you have your own prompts

- **The image composer and the image edit composer.** `[风格]` can now hold a user's own words instead of a preset. The built-in prompts handle it; a prompt of your own should tell the model to [write the style into the picture's description](../model-config.md#a-style-in-the-users-words), because no preset sentence is added for it.
- **The town.** Nothing is required. A prompt can now rely on [the new keys](../world-system.md#what-the-town-prompts-receive).

## Migration

`0112_life_choice_variant.sql` adds one nullable column, `engine.life_choices.variant`, with a check. Nothing is backfilled: an existing row is an ordinary ask.

- **Run `migrate` before the new image starts.** The new version reads and writes the column.
- **During a rolling deploy** the earlier version keeps working on the migrated table. It answers an ask in either new form as an ordinary one: the reply does not say what set it apart, and a refused ask out of temper costs chemistry one tier.

## Stored data

- A stored message with `quarrel_together` reads as an unknown action, and a stored `quarreling_together` as no event.
- A stored `streak_together` or `streaking_together` reads by the rules of the new group.

## Rollback

Redeploy the earlier version and leave the column. A `timeout_secs` you raised on a world director may be above what the earlier version accepts, and it then refuses to boot: lower it first.
