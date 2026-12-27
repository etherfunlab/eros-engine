# Migrating to v3.4.1: together actions start a cooldown, not an event

**Applies to:** every deployment whose client sends together actions or shows the character's current event.

**Before the engine is upgraded, the client must stop sending `skinny_dip_together`, `surf_naked_together` and `ski_naked_together`.** The new version answers them with `422`.

**Design:** [`2026-12-28-together-events-as-a-cooldown-design.md`](../superpowers/specs/2026-12-28-together-events-as-a-cooldown-design.md)

## What changes without touching anything

No migration, no configuration key, no switch.

- **An accepted together action starts a 30-minute [cooldown](../life-events-needs.md#the-cooldown-of-a-together-action)** where it placed an event of 30 minutes to several hours. In a cooldown no event is drawn. `sex_together` (now 30 minutes) and `fall_asleep_together` (1 to 4 hours, as before) still place an event.
- **She is dressed once.** The engine dresses her on the turn that starts the action and stores the outfit. After that the wardrobe steward decides, or a change the user asks for; without a steward, pictures keep the stored outfit for 45 minutes. A change of clothes asked for in the middle of an activity now stays.
- **The scene director and the scene secretary** are told of an outdoor, thrill or passion action, and of a free dive, for the 30 minutes. Other actions reach them through the conversation.
- **The body wash and the hot tub are passion actions.** The card's `naturism` key no longer decides them, an accepted one can be answered in the `erotic` tone, and the engine no longer writes her clothing for them.
- **The sauna is an ordinary general action.** Its clothing is unchanged; her period no longer refuses it.
- **A swim, a ski or a surf with `fkk: true`** leaves both naked for any pair, and is decided by her taste for the sport, never by `naturism`.

## What a client changes

| | Before | Now |
|---|---|---|
| `skinny_dip_together`, `surf_naked_together`, `ski_naked_together` | naturism actions | `422`; send `swim_together`, `surf_together` or `ski_together` with `fkk: true` |
| `event` on `GET …/effects` after an accepted together action | the event under way | `null`, except for `having_sex_together` and `asleep_together` |
| `changes_at` | counts the end of that event | does not count the end of a cooldown |
| the event in the answer to an accepted ask of hers (a meal, a bath) | `ends_at` up to hours away | `ends_at` 30 minutes away; a record of what was placed, not a status to show |
| the event draw during a together action | nothing until the event ended | nothing for 30 minutes |
| the event kinds `skinny_dipping_together`, `naked_surfing_together`, `naked_skiing_together` | in the enums | gone |

A status line such as "hiking together" therefore disappears. If you group the actions in your own interface, move `body_wash_together` and `hot_tub_together` to the passion group.

## Stored data

- A stored message with a removed action reads as its clothed action.
- A stored event of a removed kind reads as no event.
- An event written before the upgrade keeps its stored end, so a three-hour hike started just before it is a cooldown of up to three hours.

## If you have your own prompts

Nothing is required: no section was added or renamed. A composer or steward prompt that expects `[此刻状态]` to name the activity on every picture of it now sees it on the first one only.

## Rollback

Redeploy the earlier version. It reads the new rows as events of 30 minutes. Pictures and replies may still read an outfit stored by the new version for up to 45 minutes.
