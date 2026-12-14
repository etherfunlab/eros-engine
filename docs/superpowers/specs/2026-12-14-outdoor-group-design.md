# The outdoor group — Design

- **Date:** 2026-12-14
- **Status:** Approved
- **Type:** Engine change. No migration, no wire change, no card version.
  Behaviour change: the taste roll before the judge reads `outdoorsy` on the
  outdoor group's together actions (§3).
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-12-13-water-group-and-goodwill-design.md` §2 (the water
  group), `2026-11-27-together-action-groups-design.md` (the groups),
  `2026-11-28-dance-styles-design.md` §7 (the taste roll).

## 1. Intent

The water group becomes the outdoor group. It takes in the everyday together
actions done outdoors, and it stops being a label: every action in it reads
the card's `outdoorsy` key in the taste roll, so a persona who leans outdoors
readily says yes to them and one who stays in readily says no. *(Owner's
rulings: the rename, the membership, `outdoorsy` on the whole group.)*

**Goals.** One group, one key: an operator who sets `outdoorsy` gets a
persona whose answers to outdoor invitations follow it.

**Non-goals.** No new card key, no new wire field, no prompt sentence for
`outdoorsy`, no change to what a refusal costs, no change to the naturism or
thrill groups.

**Anti-goal.** A key written for one activity (`water`, `sea_activities`,
`camping`) losing its say to the general one.

## 2. Membership

`ActionGroup::Water` is renamed `ActionGroup::Outdoor`. Eighteen actions
*(owner's ruling)*:

| action | kind | was |
|---|---|---|
| `swim_together` | `swimming_together` | water |
| `scuba_dive_together` | `scuba_diving_together` | water |
| `surf_together` | `surfing_together` | water |
| `windsurf_together` | `windsurfing_together` | water |
| `walk_together` | `walking_together` | general |
| `jog_together` | `jogging_together` | general |
| `workout_together` | `working_out_together` | general |
| `yoga_together` | `yoga_together` | general |
| `cycle_together` | `cycling_together` | general |
| `hike_together` | `hiking_together` | general |
| `ride_horse_together` | `horse_riding_together` | general |
| `fish_together` | `fishing_together` | general |
| `catch_fish_together` | `catching_fish_together` | general |
| `camp_together` | `camping_together` | general |
| `farm_together` | `farming_together` | general |
| `stargaze_together` | `stargazing_together` | general |
| `sunbathe_together` | `sunbathing_together` | general |
| `bbq_together` | `barbecuing_together` | general |

The general group keeps *(owner's ruling)*: `massage_together`,
`sing_together`, `drink_together`, `smoke_together`, `hot_spring_together`,
`sauna_together`, `fall_asleep_together`, `view_house_together`,
`hotpot_together`, `treat_meal`, `treat_milk_tea`, `ask_treat_meal`,
`ask_treat_milk_tea`, `cook_together`, `quarrel_together`,
`buy_car_together`, `seafood_together`, `high_speed_rail_together`.

*(Builder's call)* `dance_together` and `custom_together` are on neither list
and stay general, as does the `formal_dinner_together` kind her own request
writes. The thrill group's outdoor activities (ski, rock climbing, hunting,
adventure) stay thrill and read `risky` alone. The naturism group does not
change: the naked counterparts of outdoor kinds stay there and read
`naturism` alone.

## 3. The taste roll

`outdoorsy` reads as a taste: `outdoor` is `love`, `indoor` is `dislike`,
`neutral` (or absent) is none. For an outdoor-group action `taste_of`
(`pde.rs`) reads, in order *(owner's choice: the activity's own key first)*:

1. **The activity's own key**, when it is `love` or `dislike`: `water` for
   `swim_together`; `sea_activities` for `surf_together`,
   `windsurf_together` and `scuba_dive_together`; `camping` for
   `camp_together`.
2. **`outdoorsy`**, when it is `outdoor` or `indoor`.
3. **`risky`**, for `surf_together`, `windsurf_together` and
   `scuba_dive_together` only, as today.

Otherwise nothing is rolled and the judge decides. A fear lowers the result
one step as it does today: `sunbathe_together` for a persona with
`fear_heat` reads `outdoor` as neutral and anything else as `dislike`.

The roll itself (`taste_roll`), the 1:1 turns it runs on, what precedes it
(her world, her period, the pair's scope, her relationship state, the `drug`
habit) and the judge line it writes are unchanged. `outdoorsy` still reaches
no prompt *(builder's call: as `dance`, `naturism` and `risky`)*.

**On a live deployment** the roll is new for personas whose card sets
`outdoorsy`: one set to `indoor` refuses two outdoor invitations in three
before the judge, `walk_together` included; one set to `outdoor` accepts two
in three. A persona without the key is untouched.

## 4. Everything else the group touches

**Refusal cost does not change** *(builder's call)*. Each action keeps the
line it drops today: bond for jog, hike, fish, cycle, ride horse, camp, farm,
catch fish, scuba, surf and windsurf; chemistry for swim, walk, stargaze,
sunbathe, bbq, workout and yoga. The list behind the bond rule
(`OUTDOOR_ACTIONS`, `types.rs`) keeps its members and gets a name that does
not read as the group's membership. Making the whole group drop bond was
considered and left out: it would move swim off chemistry, which the water
group spec ruled to keep, and change the cost of four naked counterparts
(skinny dip, free dive, naked surf, naked yoga).

**Every other reader keeps today's outcome** for all eighteen kinds. No
reader outside tests names `General` or `Water`; each `match` on
`ActionGroup` treats `Outdoor` as it treated both. The builder checks each:
emotional tone (no), chemistry-drop end (no), story director (yes), clothing
in the picture (by kind: engine-written for the four in water and for
sunbathing, the judge's or the steward's otherwise), `fkk` (half with a
naturism counterpart, both bare without), `is_wet` (by kind).

**Wire and storage.** Nothing: `ActionGroup` is not serialized, no row holds
a group, and the card gains no field, so `spec_version` stays `1.7.3`.

## 5. Approaches

How `outdoorsy` sits beside the keys three of these actions already read:

- **A. The activity's own key first, `outdoorsy` next, `risky` last for the
  sea three.** *(Chosen.)* The more specific key wins; the general one fills
  in where the specific one is silent.
- **B. `outdoorsy` last.** The sea three would read `sea_activities`, then
  `risky`, then `outdoorsy`: a persona with `risky` written never reads
  `outdoorsy` on them, so the group's key would not cover the group.
- **C. `outdoorsy` alone.** `water`, `sea_activities` and `camping` would
  stop reading actions; the anti-goal.

## 6. Docs and downstream

Docs go in their own PR after the code PR:

- `life-events-needs.md` and `.zh.md`: the group table, the "what the group
  decides" table, the paragraph that called the water group a label, the
  taste-key table (an `outdoorsy` row; the `camping`, `water`,
  `sea_activities` and `risky` rows), the `outdoorsy` row under the persona
  settings, and the "in water" and counterpart paragraphs that name the
  water group.
- `affinity-model.md` and its translations, `api-reference.md` and `.zh.md`:
  each mention of the water group.
- `eros-character-v1.7.3.md`: the `outdoorsy` row says it is also read by
  the outdoor group's together actions.
- A migrating note: the group table a client copies changed, and
  `outdoorsy` now reaches actions.

A web issue asks the client to rename the group and move the fourteen
actions in whatever it shows by group.

## 7. Left to the builder

- The new name of `OUTDOOR_ACTIONS`.
- Tests: the group of each of the eighteen kinds and of every kind that
  stays general; each step of §3's order, the fear step and the
  untouched thrill and naturism actions; the refusal line of each of the
  eighteen actions, unchanged.
