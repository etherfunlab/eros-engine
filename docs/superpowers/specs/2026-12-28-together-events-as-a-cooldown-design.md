# Together Events as a Cooldown — Design

- **Date:** 2026-12-28
- **Status:** Approved by the owner, 2026-12-28
- **Type:** Engine change, for the release after v3.4. No migration. No wire
  field changes, but three action names and three event kinds are removed, and
  what some fields say changes (§9).
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-11-20-together-actions-state-in-picture-and-genome-routes-design.md`
  (a together action places an event), `2026-11-28-wardrobe-steward-design.md`,
  `2026-12-03-scene-director-and-secretary-design.md`,
  `2026-12-04-turn-facts-and-scene-state-design.md`,
  `2026-12-22-body-wash-and-hot-tub-together-design.md`.

Terms: the **steward** is `[tasks.pde_wardrobe]`, the **director**
`[tasks.pde_scene]`, the **secretary** `[tasks.scene_extraction]`. The **start
turn** is the turn that accepts a together action, or her reply to the user's
yes to an ask of hers that places a together kind.

## 1. Intent

*(Owner.)* A together action was given a foreground event to stop a picture
drawn from the previous one (`image_ref: previous`) from carrying the old
scene over unconditionally. The event then did the same thing in reverse: it
replaces the old scene unconditionally, for as long as it runs. There was no
steward and no director then; there are now, and they can decide by what is
happening. **The unconditional becomes conditional**, and most together
actions no longer need a foreground event.

What the owner sees today: the user asks her to change, she agrees, and the
steward should remember what she wears next; a together action then resets it.
Two causes, both the event's:

- In water, naked, or under `fkk`, the engine dresses every picture of the
  event itself, does not ask the steward, and does not store what it wrote
  (`engine_clothing`). Over 21 days on a production deployment that was 142 of
  278 pictures taken during a together event other than sex.
- For any other kind the steward is asked, but reads the event as
  `[此刻状态]` on every turn, and its prompt changes her clothes when the
  occasion changes.

The old problem does not come back: an accepted together action's picture is
always drawn from her face (`picture_action` reads the action, not the event),
and all 372 such turns in those 21 days had a picture. A later `previous`
therefore builds on a picture of the new scene.

## 2. What the owner decided

- General and naturism kinds and the bathing kinds: no foreground event. A
  **cooldown** of 30 minutes from the start, in which no random event is
  drawn. The scene tasks are not changed.
- Outdoor, thrill, passion and water-play kinds: no foreground event, the same
  cooldown, and for its length the director and the secretary are told on
  every turn what she and the user are doing. The reply, the steward and the
  composer get only the place the director gives.
- `having_sex_together` stays as it is, lasting 30 minutes.
- `asleep_together` stays as it is, 1–4 hours, waking included.
- On a start turn into water or a naturism kind the engine dresses her once,
  as today, and **stores it**; the steward goes on from there, and a later
  request to change wins.
- `body_wash_together` and `hot_tub_together` move from the naturism group to
  the passion group. They get no outfit ladder and no engine clothing: the
  action's words and the steward are enough for the picture.
- The bathing kinds are the plain shower, bath and hot spring; the water-play
  kinds are the outdoor and naturism activities in water. Both are
  sub-classes, not groups.
- `sauna_together` is an ordinary general kind. Its clothing keeps the sauna
  ladder of 2026-12-05 and `fkk`. There is no other sauna action.
- `skinny_dip_together`, `ski_naked_together` and `surf_naked_together` are
  removed: a swim, a ski or a surf with `fkk` comes to much the same. The other
  naturism kinds stay as distinct things to do, with a different threshold and
  a different contrast for her than an everyday activity with `fkk`.
- Those three are sports, so what she thinks of the sport decides, not what she
  thinks of naturism. With `fkk` they are fully naked for every pair.

## 3. Goals, non-goals, anti-goals

**Goals.** What she changed into survives a dry together action unless the
steward finds a reason; what she wore into the water or took off is still so
on the next picture; the conversation can move on without the event holding
her there.

**Non-goals.** The judge's choice of `image_ref`; the director's and the
steward's prompts; dates and trips together; any event of hers that no
together action places; a new storage for clothes.

**Anti-goals.** She must not be dressed again one picture after a naked swim.
Nothing that counts together events as history may lose them: her state, the
"ate together in the last four hours" rule, the bath ask's "not washed since",
the story director.

## 4. Approaches

1. **A row in a slot of its own** *(taken)*. The event is still written, for
   30 minutes, but occupies neither the foreground nor the background. "In the
   cooldown" is "that row is under way".
2. **No row; derive the cooldown from the user's message.** Every reader of
   the history would have to read messages and `life_choices` instead of one
   table.
3. **A row that ends at once, the cooldown computed from its start.** An early
   end (another action begins, chemistry drops) could not be expressed.

The owner was told 1 is the only sensible one, and why.

## 5. The together slot

`Slot` gains `Together`. `EventKind::slot()` gives it to every kind with a
`together_group()` except `having_sex_together` and `asleep_together`, which
stay `Foreground`. Every kind in the slot lasts 30 minutes, those that lasted
hours included. `having_sex_together` lasts 30 minutes.

`CurrentEvents` gains `together: Option<EventRecord>`, read as the foreground
is (its text and `fkk` included). `foreground` never holds such a row.

**Writing.** A together kind, `having_sex_together` or `asleep_together`
starting ends the foreground *and* the together row under way; so does
everything that ends the foreground today (a date opening, a separation, an
accepted confession). Row keys, `message_id`, the vehicle rules (a
`custom_together` beside a vehicle still lasts one second) and the date rules
are unchanged. A chemistry drop ends the kinds of `ENDS_ON_CHEMISTRY_DROP` as
today, which ends the cooldown.

**Who reads the slot.** A reader of `foreground` that is not listed here
stops seeing these kinds.

| Reader | Reads |
|---|---|
| The event draw | a together row under way blocks every draw, as a foreground does. The insert's own guard already does |
| Director, secretary | §6 |
| `[对方]` (partner's gender) | on the start turn as today; later in the cooldown for the kinds of §6, so a partner in the scene is drawn with the right gender |
| Her asks: `sleep_together` (`HOLDS_BACK_INTIMATE_ASKS`), meals, the bath, bail | held back by either slot, by the same kinds as today but the sauna (§8) |
| The step up from her bath | the shower or bath in the slot |
| The tone rolls (`focused`, everyday `erotic`, `drowsy`) | the kind in either slot, so each rolls as it does today |
| Sleep (arrival, status, the spans she was awake) | either slot counts as something under way |
| The start turn | the kind it places stands in for whatever is under way in *either* slot, as it replaces the foreground today |
| Whether an accepted action starts something new (`starts_event`) | the slot of the placed kind |
| Her offline state, "on a vehicle" | the foreground alone |
| The judge's `[近期事件]`, the `正在经历` of her greetings and asks | the foreground alone: they no longer name the activity. The judge has the conversation; an event in front of it would be the unconditional rule again |

History readers (her state by `started_at`, the meal and wash rules, the story
director, `ever`) read rows, not slots, and are unchanged.

## 6. What the scene tasks are told

A kind is *told to the scene tasks* when its group is outdoor, thrill or
passion, or it is a water-play kind. Water play is: `swimming_together`,
`scuba_diving_together`, `surfing_together`, `windsurfing_together` (outdoor
kinds already) and `free_diving_together`.

While such a row is under way, `[此刻状态]` in the director's and the
secretary's payloads carries its label, worded as today with the text and the
naked suffix. For every other kind of the slot it does not. The composer's and
the steward's `[此刻状态]` and the reply's `正在经历` carry no kind of the slot
after the start turn.

The director may leave the activity when the conversation has: its prompt
already puts what she just said over the state.

**The start turn of a user's action** reads as today for every reader: the kind
counts as live in the reply (`刚开始`) and in the composer's and the steward's
`[此刻状态]`, `[最近场景]` is emptied, and the secretary, which runs after the
row is written, is told the kind whatever its group. For a meal or a bath that
answer is how the place reaches later turns.

**Her reply to an accepted ask of hers** counts the kind it just placed as live
too, in her words and in her picture. The caller hands it over, since the
stored row is no longer a foreground. The picture keeps its `[最近场景]`, as
today: it ends with the line she just said, and no user message says what is
happening.

## 7. Clothing

**On the start turn** she is dressed exactly as today: the swim ladder, the
sauna ladder, a naturism kind's nothing, an outfit kept into the water, `fkk`,
the coat, a torn fight.

**Then it is stored.** The picture of a start turn writes her outfit to the
scene state whoever dressed her, as *shown*: `fkk`'s half undress, the coat
and the torn suffix included. Today the engine's line is not written and the
others are written without what is shown over them. `having_sex_together` and
`asleep_together` keep today's rule, and so does an `ask_wear` with `fkk`,
whose half undress is for that turn alone *(owner's ruling of 2026-12-05)*.

**After the start turn** the engine dresses her for no kind of the slot, and
`fkk`, the coat and the torn fight are not applied again. The steward is asked,
with the stored line as `[上次穿着]`. A reply without a new outfit carries a
stored line the engine wrote, with or without a steward configured, inside the
same 45 minutes.

**Without a steward** the judge names no clothing on a 1:1 turn, so she would
be dressed from her appearance one picture after a naked swim. A picture that
nothing else dresses therefore takes the stored line, when the engine wrote it
and it is inside the 45 minutes. It comes last, after every other source.

**An outfit the user asked for keeps its `wear`** when the steward's answer is
the stored line unchanged. `wear` is what lets it into the water: without this,
a bikini she was asked into and swam in would be lost to the ladder at the next
hot spring, because one of the swim's pictures came from the steward.

- **`body_washing_together`, `hot_tub_together`:** no engine line on the start
  turn either; the steward is asked.
- **`sauna_together`** still takes a swimsuit, towel, bathrobe or yukata she
  changed into, like the hot spring.
- **`sex_together` with `remain_clothing: true`** asked during a cooldown finds
  no foreground and reads her stored outfit, which is now right.

## 8. Regrouping

**The passion group** gains `body_washing_together` and `hot_tub_together`.
Whatever reads the group follows:

- The card's `naturism` key is no longer rolled for them.
- An accepted one is a fixed moment of the `erotic` tone, as her own offer
  already is.
- Fame moves as for the passion group.

Kept: the compatibility gate without a bypass, chemistry as the line a refusal
drops, the emotional tone, the end on a chemistry drop, the world limits of
the hot tub, and that they are in water. The `having_sex_together`-only rules
(her virginity, `EventKind::SEX`, `protection`, `remain_clothing`, the
`[亲密]` section) do not extend to them.

**`is_wet`** loses the sauna: her period no longer rolls against it, it does
not hold back `sleep_together`, and it does not count as having washed. It
keeps the bathing kinds (`showering_together`, `bathing_together`,
`hot_spring_together`, `naked_hot_spring_together`), the water-play kinds, the
body wash and the hot tub. Two readers of `is_wet` go on treating the sauna as
they do now, since its clothing does not change: what she changed into is kept
into it, and no coat goes over nothing in it.

**The three removed kinds.** The actions `skinny_dip_together`,
`ski_naked_together`, `surf_naked_together` and the kinds
`skinny_dipping_together`, `naked_skiing_together`, `naked_surfing_together` go
from the code.

- A swim, a ski and a surf then have no naturism counterpart, and by the
  existing rule `fkk` leaves both sides naked in them, for every pair. Today it
  half undresses a romance-compatible pair and does nothing for any other.
- With `fkk` they are read as what they are: a swim and a surf by the card's
  `outdoorsy` (`water` first for a swim), a ski by `risky`, none by
  `naturism`; the reply takes no emotional tone from the group, and a refusal
  drops the line of the clothed action.
- A request that sends a removed action is answered 422, as any unknown one.
- A stored message with one reads as its clothed action, as a stored
  `ask_for_dance` reads as `dance_together`. A stored event row of a removed
  kind reads as no event. There are 12 such messages on the production
  deployment.

## 9. What a client sees

- `GET …/effects`: `event` is `null` during a cooldown, so a status line such
  as "walking together" disappears; `asleep_together` and
  `having_sex_together` still show. `changes_at` does not count the end of a
  cooldown.
- The answer to an accepted ask of hers still carries the event it placed,
  now with a 30-minute `ends_at`. It is not something to show as under way.
- The event draw answers "nothing" for 30 minutes.
- The three removed action names are answered 422, and the three kinds are gone
  from the enums. A client stops sending the actions before the engine is
  deployed.

A migrating guide says this, and an issue goes to the web repository.

## 10. Deploying

- Rows written before the release keep their stored `ends_at`: a hike of three
  hours is a cooldown of up to three hours, once.
- A rollback reads the new rows as foreground events of 30 minutes.

## 11. Known, left as it is

- An accepted `eat_together`, `formal_dinner`, `sleep_together` or
  `fall_asleep_together` of hers has no picture, so a `previous` right after
  it may build on the old scene. The judge's prompt decides.
- A picture by the steward that rewords the outfit she was asked into loses its
  `wear`, and the next water action takes the ladder.
- A start turn without a picture stores no outfit, as an accepted `ask_wear`
  without one does.
- In a group, her picture during a cooldown says nothing of the activity.

## 12. My calls, for the owner to overturn

- 30 minutes for every kind of the slot, the 2–3 hour ones included.
- The same treatment when the event comes from an ask of hers.
- A start turn stores what is *shown*, so a half undress from `fkk` lasts
  until she changes.
- The partner's gender stays in pictures for the kinds told to the scene
  tasks.
- The judge is not told of a cooldown.
- Without a steward, a picture falls back to the line the engine stored; an
  unchanged outfit keeps its `wear`.
- The tone rolls and her asks behave during a cooldown as during the event
  today.
- Streaking, naked hiking and the other naturism kinds on land are not told to
  the scene tasks, by the letter of §2.

## 13. Left to the builder

Names of helpers; which now unreachable branches of `water_clothing_for`,
`worn_before` and `coat_over` can go; test layout. Documentation is a pull
request of its own after the code: both languages of `life-events-needs` and
`api-reference`, `model-config`, the example configuration's comments, and
the guide.

Tests cover: each kind's slot and length; the draw blocked at 29 minutes and
open at 31; a new action, sex and falling asleep each ending the row; the
director and secretary told for a hike and not for a meal; the turn
after a naked swim reading 什么都没穿 as `[上次穿着]` with no engine line, and
without a steward still wearing nothing; a swim with `fkk` naked for both kinds
of pair; a stored `skinny_dip_together` reading as a swim; an
`ask_wear` during a cooldown surviving the next picture; the step up from her
bath; meals and washes still counted. Whether the pictures look right is for
the owner to judge on the test deployment.
