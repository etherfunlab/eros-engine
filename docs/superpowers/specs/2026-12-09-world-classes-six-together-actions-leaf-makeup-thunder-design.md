# Four world classes, six together actions, a leaf to wear, two card keys, makeup, changing and thunder — Design

- **Date:** 2026-12-09
- **Status:** Approved
- **Type:** Engine change. No migration. Wire change: additive (six together
  actions, one `ask_wear` style, two `art_metadata` keys inside card v1.6.1,
  three drawable life-event kinds, six never-drawn together kinds). No new
  route, frame or config key.
- **Owner:** enriquephl (sole dev)
- **Release:** the next version, with #674
- **Builds on:** `2026-12-09-card-v1-6-1-design.md` (the fit table, the
  worlds), `2026-12-09-unclothed-world-battle-maidens-and-four-wear-styles-design.md`
  (`unclothed`, the torn line, `leaves`), `2026-12-05-fkk-and-thrill-moves-design.md`
  and `2026-12-05-fkk-half-undress-wording-design.md` (`Undress`, the half
  line), `2026-11-28-dance-styles-design.md` (the taste roll),
  `2026-12-08-card-v1-5-persona-keys-weather-rides-and-coat-design.md`
  (`bet` in place of `risky`, `raining`), `2026-12-01-ask-wear-design.md`
  (`ask_wear`), `2026-12-08-card-v1-6-cooking-treats-and-meal-invitations-design.md`
  (the treat habit roll).

## 1. Intent

Six pieces, each read where the engine already has a place for it.

1. **World classes.** The twenty-eight worlds fall into four classes. Each
   class carries the part of the fit table its worlds share, and each world
   writes only how it differs from its class. Today's lists are kept to the
   kind; a new world-bound kind is then decided per class, with a world
   excepted when it must be.
2. **`leaf`**, an `ask_wear` style: a few leaves and nothing else, distinct
   from `leaves` (树叶做的衣服, the leaf bikini).
3. **Six together actions:** sparring, a quarrel, buying a car, camping, a
   barbecue, hunting.
4. **Two card keys**, `fighting` and `camping`, tastes of the
   love / neutral / dislike kind, added to card v1.6.1 without a new version.
5. **Two life events for a female persona:** doing her makeup and changing
   clothes. Every picture while either is under way shows her clothes half
   undone, as if it carried `fkk: true`.
6. **Thunder**, a life event drawn only right after rain.

**Goals.** The above. **Non-goals.**

- No fit of any existing kind changes in any world (§2.4).
- The class reaches no prompt: not the scene director's line, not the
  reply, the judge, the composer or the steward. It is not on the wire and
  not a card key; it follows from `setting`.
- No oil massage: `massage_together` with the user's own words covers it.
- No cold war, status change or affinity move from a quarrel beyond what
  the judge scores on the turn.
- No life event reads `fighting` or `camping`.
- No picture on the message of the three new drawable kinds.

**Anti-goal.** A card without the new keys gets byte-for-byte the prompts,
cues, draws and thresholds it gets today, in every world, except where a
new kind or action is itself in play.

## 2. World classes

### 2.1 The four classes

`WorldClass` (code name; docs call it the world's class): `modern`,
`fantasy`, `scifi` (science fiction and steampunk; the wasteland is one of
them), `cyber`. The owner's rule:

- **modern:** from the Industrial Revolution on, the Industrial Revolution
  included;
- **fantasy:** fantasy, and every age before the Industrial Revolution, up to
  and after the age of discovery. The ancient worlds are fantasy because what
  the engine presents is a literary antiquity that borrows the backdrop, not a
  historical reconstruction;
- **scifi:** science fiction and steampunk; the wasteland counts here;
- **cyber:** cyberpunk.

| class | worlds |
|---|---|
| modern | `modern`, `racing`, `industrial_revolution`, `wartime_spy`, `communist_utopia`, `monster_trainer`, `unclothed`, `dream` |
| fantasy | `fantasy`, `mythology`, `battle_maidens`, `mmorpg`, `paleolithic`, `ancient`, `medieval`, `steppe`, `shang`, `renaissance`, `age_of_discovery`, `ancient_rome`, `ancient_greece`, `ancient_egypt`, `hellenistic` |
| scifi | `steampunk`, `wasteland`, `space` |
| cyber | `cyberpunk`, `digital` |

`Setting::class()` returns it. Absent or unknown `setting` reads as `modern`,
so its class is `modern`.

### 2.2 The class's base list

Each class has one base list of the world-bound kinds: the list of its
namesake world as it is today, plus `car_buying_together` where §4.3 puts it.

| class | base list |
|---|---|
| modern | the modern kinds (today's `modern` list), `car_buying_together` |
| fantasy | `on_the_road`, `on_a_carriage`, `fighting_together` |
| scifi | today's `steampunk` list, `car_buying_together` |
| cyber | today's `cyberpunk` list, `car_buying_together` |

### 2.3 Each world's difference

A world's list is its class's base, plus the kinds it adds, minus the kinds
it removes. `dream` alone is not written this way: it has every world-bound
kind, as today.

| world | adds | removes |
|---|---|---|
| `modern`, `racing` | | |
| `industrial_revolution` | `on_a_carriage` | `taking_selfie`, `gaming`, `on_a_bus`, `on_a_taxi`, `on_a_plane`, `driving`, `disco_together`, `on_high_speed_rail_together` |
| `wartime_spy` | `fighting_together` | `taking_selfie`, `gaming`, `disco_together`, `on_high_speed_rail_together` |
| `communist_utopia` | | `police_encounter`, `saw_bag`, `saw_clothes`, `out_shopping`, `house_viewing_together`, `want_to_quit_job`, `car_buying_together` |
| `monster_trainer` | `on_the_road`, `fighting_together` | `on_a_plane` |
| `unclothed` | | `saw_clothes` |
| `fantasy`, `mythology`, `battle_maidens` | | |
| `ancient`, `medieval`, `steppe` | `watching_show` | |
| `shang` | `watching_show`, `showering` | |
| `renaissance`, `age_of_discovery` | `watching_show`, `business_trip`, `temp_work`, `want_to_quit_job`, `saw_bag`, `saw_clothes`, `out_shopping`, `admiring_art`, `house_viewing_together` | |
| `ancient_rome`, `ancient_greece`, `ancient_egypt`, `hellenistic` | the renaissance adds, `showering` | |
| `mmorpg` | `watching_show`, `saw_bag`, `saw_clothes`, `out_shopping` | |
| `paleolithic` | | `on_a_carriage` |
| `steampunk` | | |
| `wasteland` | `driving`, `on_the_road`, `fighting_together` | every kind of today's `steampunk` list but `cycling_together` (`car_buying_together` stays) |
| `space` | `taking_selfie`, `gaming`, `on_a_bus`, `on_a_taxi`, `on_a_plane`, `driving`, `disco_together`, `on_high_speed_rail_together`, `fighting_together` | `on_a_carriage` |
| `cyberpunk` | | |
| `digital` | | `hospitalized`, `post_surgery`, `on_a_cruise`, `on_a_bus`, `on_a_taxi`, `on_a_plane`, `saw_bag`, `saw_clothes`, `out_shopping`, `admiring_art`, `cycling_together`, `house_viewing_together` |

### 2.4 What does not change

Every world's list, with `car_buying_together` set aside, is today's list to
the kind; a test checks the twenty-seven old kinds world by world against
today's table (spec 2026-12-09-card-v1-6-1-design.md §7.3). `strip` and
`streaking` still fit every world with clothes (`Setting::has_clothes`).
`fits`, `WORLD_BOUND` and every reader of them keep their meaning; only how a
world's list is written changes.

## 3. `leaf`

`ask_wear` gains the style `leaf`: a few leaves over her, and nothing else.
It is not `leaves` (树叶做的衣服), which stays as it is.

| | `leaf` |
|---|---|
| group | naturism (as `leaves`, `towel`, `naked_apron`) |
| the ask's words (judge, reply action context, composer user line) | 想让你只用几片树叶遮住身体 |
| the judge's line | `[用户动作] 对方想让你只用几片树叶遮住身体（accept：只用几片树叶遮着；refuse：不换）` |
| her clothing when accepted, steward on or off | 身上只用几片树叶遮着; the steward is not asked, as for `towel` |
| `fkk: true` | ignored, as on `topless`: the ask is the plain one |
| refusal | chemistry, as every `ask_wear` but `topless` |
| kept into the water | no |

As every naturism style: no romance gate; the `naturism` key rolls before the
judge (in `battle_maidens` a `neutral` or absent `naturism` reads as `love`;
in `unclothed` every `ask_wear` is refused before the judge at no cost); her
reply is `emotional` while that tone is on, accepted or refused. Afterwards
the picture stores the line as her outfit with the style, as every style.

## 4. Six together actions

### 4.1 The table

| action | event | label | lasts | group | refused costs | world |
|---|---|---|---|---|---|---|
| `spar_together` | `sparring_together` | 和对方切磋 | 1 h | thrill | bond | every |
| `quarrel_together` | `quarreling_together` | 和对方吵架 | 1 h | general | nothing | every |
| `buy_car_together` | `car_buying_together` | 和对方一起买车 | 1 h | general | chemistry | bound (§4.3) |
| `camp_together` | `camping_together` | 和对方一起露营 | 2–3 h (`mid`) | general | bond | every |
| `bbq_together` | `barbecuing_together` | 和对方一起烧烤 | 1 h | general | chemistry | every |
| `hunt_together` | `hunting_together` | 和对方一起打猎 | 2–3 h (`mid`) | thrill | bond | every |

None carries a field. None happens in water, so her period rolls nothing for
any. None has a naturism counterpart, so `fkk: true` on any of them puts both
of them naked, as on every together action without one. Each is placed,
pictured, told to the story director (both groups reach it) and refused as
the other actions of its group are. None of the six kinds is drawn.

The actions' words, read by the judge, the reply and the composer, follow
the existing pattern: 想和你切磋, 想和你吵架, 想和你一起买车, 想和你一起露营,
想和你一起烧烤, 想和你一起打猎.

### 4.2 Per action

- **`spar_together`.** A friendly bout between the two of them, not a fight
  side by side (`fight_together`). It fits every world, whereas
  `fighting_together` is bound. Its taste key is `fighting` when that is
  `love` or `dislike`, `risky` otherwise (§5), as `bet` takes `bet` over
  `risky`. In `battle_maidens` a spar tears her clothes as a fight does:
  while `sparring_together` is under way, the turn that starts it included,
  her clothing line in the picture and the reply reads
  `{line}，在战斗中被撕破了大半` (`衣服在战斗中被撕破了大半` with no line), on a
  1:1 turn, a group speaker's turn and her own message; the stored outfit and
  `inputs.clothing` keep the untorn line (`torn_in_fight`). A hunt tears
  nothing.
- **`quarrel_together`.** A quarrel the user starts with her, as a scene.
  Accepted, it places `quarreling_together`; her reply is `emotional` while
  that tone is on, accepted or refused, as a naturism action's is. A
  refusal costs nothing (no tier drop). It reads no cold war, status or
  life choice, and writes none; what the judge scores on the turn is all
  the affinity it moves.
- **`buy_car_together`.** Bound to a world (§4.3), so a world without it
  refuses before the judge at no cost, as `view_house_together` is refused.
  Accepted, it gives her nothing: no possession is written, no `car` give is
  implied, `loves_money` does not read it.
- **`camp_together`.** Its taste key is `camping` (§5). It joins the outdoor
  actions whose refusal drops bond (`jog_together`, `hike_together`,
  `ski_together`, `fish_together`, `cycle_together`, `ride_horse_together`).
- **`bbq_together`.** A habit action as `treat_meal` is: she takes one
  `cuisine`, which counts as a give of it for the habit roll (`gluttony`
  `false` or `diet` `true`), the needs it moves and the lingering effect
  (`{"item": "cuisine", "quantity": 1}`). `fear_heat` does not read it.
- **`hunt_together`.** A thrill action; the `risky` key rolls before the
  judge. The engine decides nothing about a catch.

### 4.3 Where a car can be bought

`car_buying_together` is the twenty-eighth world-bound kind. It is in the
modern, scifi and cyber bases and not in fantasy's (§2.2); `communist_utopia`
removes it; `dream` has it. So every world of those three classes has it,
`industrial_revolution` and `wasteland` included, except `communist_utopia`;
no fantasy world has it.

## 5. Two card keys

Card v1.6.1 gains two `art_metadata` keys with no new `spec_version`, as
`unclothed` and `battle_maidens` came after it:

| key | values | sentence for `love` | sentence for `dislike` | the actions it reads |
|---|---|---|---|---|
| `fighting` | `love`, `neutral`, `dislike` | 你爱打架。 | 你不爱打架。 | `fight_together`, `spar_together`, in place of `risky` when `love` or `dislike` |
| `camping` | `love`, `neutral`, `dislike` | 你爱露营。 | 你不爱露营。 | `camp_together` |

Absent or any other value reads as `neutral`, which adds no sentence and
rolls nothing (for `fighting`, `risky` decides as today). The two sentences
come after `underwear`'s, `fighting` first, in every reply prompt that
carries the trait sentences. The roll is the taste roll: `love` accepts two
times in three before the judge, `dislike` refuses two times in three at the
cost of any refusal. A rule that refuses before the judge comes first: in a
world without `fighting_together`, the world refuses `fight_together`
whatever `fighting` says. No fear reads either action.

## 6. Doing her makeup, changing clothes

### 6.1 The kinds

| kind | label | category | weight | cooldown | lasts | gate | world | cue |
|---|---|---|---|---|---|---|---|---|
| `doing_makeup` | 在化妆 | `short` | 2 | 24 h | 30 min | `art_metadata.gender` is `"female"` | every | `（你正在化妆。）` |
| `changing_clothes` | 在换衣服 | `short` | 2 | 12 h | 30 min | `art_metadata.gender` is `"female"` | every world with clothes | `（你正在换衣服。）` |

Both are told, never offline, carry no picture on their own message, and are
not told in the `emotional` tone. During `traveling_together` the cue is
`（你们一起出来玩，正在化妆。）` and `（你们一起出来玩，正在换衣服。）`; during
her own background it opens with the background, as every incident's does.
Both are indoor (`outdoorsy: outdoor` weighs them down, `indoor` up, as the
other indoor kinds). No background rules them out, `hospitalized` included.
`changing_clothes` fits a world as `strip` does: every world but `unclothed`.
`doing_makeup` fits every world.

### 6.2 Half undone in every picture while either is under way

While `doing_makeup` or `changing_clothes` is her foreground, she is half
undressed (`Undress::Half`) exactly where an event under way with `fkk`
undresses her today: her clothing line in the picture's `[此刻穿着]` and in
the reply's outfit line is `half_over` of the line she would otherwise wear
(`{line}，解开了一半`, `衣服，解开了一半` with no line; a naked line, 半裸 and a
line already half undone stay), on a 1:1 turn, a group speaker's turn and a
message she sends on her own. Unlike a together kind's `fkk`, it reads no
pair: compatible or not, every rung, it is `Half`. The rows store no `fkk`,
and `[此刻状态]` reads the plain label, with no fkk suffix. What the picture
stores as her outfit, its `inputs.clothing` and the scene state keep the line
itself, as for every `fkk`.

**Decorum.** A persona whose `art_metadata.decorum` is `love` is not half
undone while `doing_makeup` is under way: she is dressed as she would be
with no event. `changing_clothes` undoes her whatever `decorum` says;
`neutral`, `dislike` and absent change neither.

The turn rules an event's `fkk` follows today hold: on a turn an accepted
`ask_wear` dresses, the ask's own `fkk` decides and the event's never; on a
turn a passion act dresses, none applies; starting a together action ends the
incident, and with it the half undress. A `sex_together` with
`remain_clothing: true` asked while she is half undone by one of the two
keeps her as she was, half undone, as it keeps the half undress of an `fkk`
event under way today (`worn_before`). In `unclothed` no `fkk` undresses her
(she wears 什么都没穿).

## 7. Thunder

| kind | label | category | weight | cooldown | lasts | gate | cue |
|---|---|---|---|---|---|---|---|
| `thundering` | 外面在打雷 | `short` | 2 | 24 h | 30 min | her newest event, of any kind, is `raining`, and it ended no more than 1 hour before the draw | `（外面打雷了。）`; during `traveling_together`, `（你们一起出来玩，外面打雷了。）` |

A draw never happens while an incident is under way, and `raining` is one, so
"right after rain" means: rain has just ended and nothing has been drawn since.
`raining` leads to `thundering` as a follow-on prior (factor 3), so inside its
window it weighs 6. Told, never offline, no picture, every world, no intimacy
gate, neutral (neither outdoor nor indoor), not told in the `emotional` tone,
no season; no background rules it out. The caller's `kinds` can allow it, and
the gate still applies.

## 8. Approaches

For the world classes (the other five pieces extend tables that exist, one
sensible way each):

1. **A base list per class and each world's difference** (chosen). Four
   lists and a short difference per world replace the sixteen whole lists;
   every world keeps today's kinds; a new bound kind is decided per class,
   with a world excepted where it must be.
2. **The sixteen lists kept, a class label added**: rejected. Nothing shared
   is drawn out, and the next bound kind still means editing a list per
   world.
3. **A world either takes its class's list whole or keeps its own**:
   rejected. Most worlds would keep their own list, so it differs little from
   today.

A fourth reading, one list per class that every world of the class shares,
was rejected by the owner: it would change about half of the worlds
confirmed one by one in v1.6.1.

## 9. Rulings

**Owner's:** four classes by the rule of §2.1, the ancient worlds in fantasy
for the reason given there; the base-and-difference structure with no world's
existing kinds changed; the class not reaching any prompt; buying a car in
the modern, scifi and cyber classes and not in fantasy, with
`communist_utopia` excepted; no oil massage; the quarrel as a scene, its event,
the `emotional` reply, no refusal cost, nothing of the cold war or status;
`leaf` as leaves alone, apart from `leaves`; `fighting` and `camping` as
love / neutral / dislike keys in card v1.6.1 without a new version; makeup and
changing for a female persona only, both half undone in every picture while
under way whatever the pair, except that a `decorum: love` persona is not
half undone while doing her makeup; thunder drawn only right after rain; a
spar tearing her clothes in `battle_maidens` as a fight does, a hunt not.

**Engine's calls** (open to overturn): which class each world not named by
the owner's rule takes (`space` scifi; `digital` cyber; `monster_trainer`,
`communist_utopia`, `unclothed`, `wartime_spy`, `dream` modern; `mmorpg`,
`battle_maidens`, `paleolithic` fantasy); each class's base being its
namesake world's list; `industrial_revolution` and `wasteland` able to buy a
car; every key, kind, action, style and label name and every sentence and cue
above; `leaf`'s words, its engine-written line and `fkk` ignored on it;
sparring and hunting as thrill, the other four general; `fighting` reading
`fight_together` and `spar_together` in place of `risky`; camping joining the
outdoor bond-cost actions; the barbecue as a habit action on `gluttony` and
`diet`; camping and hunting lasting 2–3 hours; the quarrel's `emotional` tone
on a refusal too; the weights, cooldowns and lengths of the three drawn kinds;
the half undress reaching the reply's outfit line, group turns and her own
messages, as an event's `fkk` does, and a `remain_clothing: true` sex asked
during it; thunder's one-hour window, its follow-on
factor, and its gate reading her newest event of any kind; no picture on the
three new kinds' messages.

## 10. Left to the builder

- How `Setting::class()`, the base lists and the differences are written,
  and how `bound_kinds` becomes a set computed from them (a `const` list per
  world is no longer required).
- Where `Undress::Half` for the two kinds enters: `EventKind::undressed_by_fkk`
  or its callers (`foreground_undress` and the turn's `undress`), so long as
  the 1:1, group and own-message paths all read it and the label carries no
  fkk suffix; and how those paths get `decorum`, which today only the trait
  sentences and the steward read from `art_metadata` (`PersonaTraits` does
  not carry it).
- Where the thunder gate reads her newest event and its end in the draw
  input, and how the follow-on prior is wired.
- Every exhaustive match, list, DTO, OpenAPI schema and table test a new
  action, kind, style or key must join; the compiler and the existing tests
  find them.

## 11. Known and accepted

- `changing_clothes` shows a stranger-level pair, or a pair that is not
  romance-compatible, her clothes half undone in a picture the user asks for.
- `industrial_revolution` can buy a car though it has no `driving`; the
  `wasteland` can too.
- Thunder is rare: it needs a draw within the hour after rain ends.
- A quarrel's refusal costs nothing, so the user can ask again freely.
- `fighting` reads neither the quarrel nor hunting.
- A `fighting: love` persona in a world without `fighting_together` still
  refuses `fight_together` before the judge; she still spars.
- `buy_car_together` with `fkk` has both of them naked at the dealer.
- An engine before this version rejects the six actions and `leaf`, ignores
  the two keys, and never draws the three kinds.

## 12. Tests

- The classes: each of the twenty-eight worlds' class; `class()` of absent
  and unknown `setting` is `modern`.
- The fit table: the twenty-seven old kinds world by world against today's
  table, unchanged; `car_buying_together` per world as §4.3; `dream` has
  every bound kind.
- `leaf`: wire name round trip; group naturism; the words, the judge line;
  the engine line with the steward on and off; `fkk` ignored; refusal drops
  chemistry; refused before the judge in `unclothed`; the `naturism` roll and
  its `battle_maidens` reading.
- The six actions: wire names, events, labels, lengths, groups; the refusal
  cost of each (nothing for the quarrel); the quarrel's `emotional` tone
  accepted and refused; the world refusal of `buy_car_together` at no cost in
  each world without it; the barbecue's habit roll on `gluttony` and `diet`,
  its cuisine give for needs and the lingering effect, `fear_heat` not read;
  `fkk` putting both naked; none drawn; in `battle_maidens` the torn line
  during `sparring_together` on the three paths and none during
  `hunting_together`.
- The keys: the four sentences and their order after `underwear`; `fighting`
  over `risky` on `fight_together` and `spar_together` for `love` and
  `dislike`, `risky` for `neutral` and absent; `camping` on `camp_together`;
  the world refusal before `fighting`; wrong shapes read as absent; a prompt
  without the keys byte-identical.
- Makeup and changing: the female gate; `changing_clothes` not in
  `unclothed`; the cues, plain and during `traveling_together`; `Half` in the
  picture and the reply on a 1:1 turn, a group turn and her own message, for a
  compatible and an incompatible pair; `decorum: love` leaving her
dressed during `doing_makeup` and half undone during `changing_clothes`, the
other `decorum` values changing neither; the plain `[此刻状态]` label; the
  stored outfit untouched; an accepted `ask_wear` turn and a passion turn
  unaffected; no picture on their messages.
- Thunder: eligible only when the newest event is `raining` that ended within
  the hour; not after an hour, not with another event between; weight with
  the prior; the cues; any world.

## 13. Delivery

One code PR into `dev`. Then a docs PR: `docs/life-events-needs.md` (the
classes in "Her world", the table, the actions, `leaf`, the keys, the three
kinds), `docs/api-reference.md`, `docs/eros-character/eros-character-v1.6.1.md`
(the two keys, the classes beside the worlds, the spar in the battle maidens'
world), and every language those pages
exist in. A web-side issue covers the client: the six actions, `leaf` in the
`ask_wear` menu, the two keys in the card editor, and the three kinds where
the client lists event kinds.
