# Migrating to v3.1.2: the outdoor group

**Applies to:**
- clients that show together actions by group;
- operators whose cards set `outdoorsy`;
- crate users who match on `ActionGroup`.

No wire change, no migration, no config key, no card version. The water group is renamed the **outdoor group** and takes in fourteen together actions the general group held. The group is no longer a label: before the judge, every action in it rolls on the card's `outdoorsy` key.

**Design:** [`2026-12-14-outdoor-group-design.md`](../superpowers/specs/2026-12-14-outdoor-group-design.md)

The rules are in:
- [together-action groups](../life-events-needs.md#together-action-groups);
- [what she loves and dislikes](../life-events-needs.md#what-she-loves-and-dislikes) (the roll and which key reads which action);
- [what a refusal costs](../life-events-needs.md#what-a-refusal-costs).

## The groups

| Group | Actions |
|---|---|
| outdoor | `swim_together`, `scuba_dive_together`, `surf_together`, `windsurf_together` (the former water group), and from the general group `walk_together`, `jog_together`, `workout_together`, `yoga_together`, `cycle_together`, `hike_together`, `ride_horse_together`, `fish_together`, `catch_fish_together`, `camp_together`, `farm_together`, `stargaze_together`, `sunbathe_together`, `bbq_together` |
| general | `drink_together`, `smoke_together`, `fall_asleep_together`, `dance_together`, `sing_together`, `hot_spring_together`, `sauna_together`, `massage_together`, `view_house_together`, `hotpot_together`, `high_speed_rail_together`, `treat_meal`, `treat_milk_tea`, `ask_treat_meal`, `ask_treat_milk_tea`, `cook_together`, `quarrel_together`, `buy_car_together`, `seafood_together`, `custom_together` |

The naturism, thrill and passion groups are unchanged. No response carries an action's group: a client takes it from [the docs](../life-events-needs.md#together-action-groups).

## What changes on upgrade

Only personas whose card sets `outdoorsy` to `outdoor` or `indoor` behave differently; one without the key, or with `neutral`, is untouched.

On a 1:1 turn that carries an outdoor-group action no rule refused, the engine rolls before the judge, as it does for the taste keys:

| `outdoorsy` | Read as | The roll |
|---|---|---|
| `outdoor` | `love` | she accepts two times in three; the judge decides the rest |
| `indoor` | `dislike` | she refuses two times in three; the judge decides the rest |
| `neutral`, or absent | none | the judge decides |

An action's own key comes first, and `outdoorsy` reads the action only when that key is `neutral`:

| Action | Reads, in order |
|---|---|
| `swim_together` | `water`, then `outdoorsy` |
| `surf_together`, `windsurf_together`, `scuba_dive_together` | `sea_activities`, then `outdoorsy`, then `risky` |
| `camp_together` | `camping`, then `outdoorsy` |
| the other thirteen | `outdoorsy` |

So a persona set to `indoor` now turns down most invitations to walk, jog or stargaze before the judge is asked, and one set to `outdoor` takes most of them. Until this version `outdoorsy` only weighed her life events; it still does.

What does not change:

- **What a refusal costs.** Each action drops the line it dropped: bond for a jog, a hike, fishing, cycling, a horse ride, a camp, farming, catching fish and the three sea actions; chemistry for a swim, a walk, stargazing, sunbathing, a barbecue, a workout and yoga.
- **The thrill and naturism actions done outdoors** (a ski, a rock climb, a hunt, a streak) do not read `outdoorsy`.
- **A fear** still lowers the result one step: with `fear_heat`, sunbathing reads `outdoor` as no roll and anything else as `dislike`.
- **A habit action** takes its habit roll first: `bbq_together` rolls on `outdoorsy` only when the habit roll did not refuse it.
- `outdoorsy` reaches no prompt.

## Clients

If you show together actions by group, rename the water group and move the fourteen actions into it.

## Operators

Check the cards that set `outdoorsy`. A persona set to `indoor` whose character should still enjoy a walk needs the key set to `neutral`, or removed.

## Crate users

`ActionGroup::Water` is now `ActionGroup::Outdoor`, and `EventKind::together_group` returns it for the eighteen kinds above. A `match` that treated `General` and `Water` differently needs a look: fourteen kinds moved between them.

## Rolling back

Start the previous image. Nothing is stored, so there is nothing to undo.
