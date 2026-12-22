# Body Wash and Hot Tub Together — Design

- **Date:** 2026-12-22
- **Status:** Approved
- **Type:** Engine change, for the release after v3.2.0. Two together
  actions, the two event kinds they place, and two life-choice kinds of
  hers. No migration (an event kind and a life-choice kind are text columns
  with no constraint on these values). Wire changes, additive: two action
  names, two event kinds, two life-choice kinds.
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-11-27-together-action-groups-design.md` (the groups and
  what each decides), `2026-11-27-passion-group-design.md` §4 (the gate for a
  pair that is not romance-compatible), `2026-12-13-water-group-and-goodwill-design.md`
  (goodwill), `2026-12-22-life-choices-2-0-design.md` and its follow-up (her
  bath ask follows sex together; bathing together carries no sexual meaning).

## 1. Intent

Bathing together became a general activity *(owner's rulings of
2026-12-22)*: a refused `shower_together`, `bath_together`,
`hot_spring_together` or `sauna_together` drops bond, and a chemistry drop
no longer ends a shower or a bath. That leaves no co-bathing with a sexual
meaning. Two kinds take that place *(owner's ruling)*:

| Kind | What it is | The step up from |
|---|---|---|
| `body_wash_together` | 泡泡浴: one washes the other with their own body | the shower together |
| `hot_tub_together` | the two soak in a tub with water jets | the bath together |

The user can ask for either. She can offer either as a step up from the bath
her own ask started.

## 2. What the owner decided

- Both are in the **naturism group**.
- The names: `body_wash_together` (event `body_washing_together`) and
  `hot_tub_together` (event `hot_tub_together`). The tub's brand name is not
  used anywhere in the repository.
- **The user's action, a pair that is not romance-compatible:** refused
  before the judge, as `sex_together` is, with the existing reading that a
  pair at chemistry tier 5 counts as compatible. There is no bypass flag.
- **The user's action, refused:** chemistry drops one tier, whoever refused
  (the judge, the `naturism` roll, the gate). The relief goodwill and the
  bond tier give a refusal's drop applies as for any action.
- **Her own offer:** after the user said yes to her `bathe_together` ask,
  while that shower or bath is under way, she may ask once more whether to
  step it up. Her first ask is unchanged: it still places a shower or a
  bath, at even odds.
- **Goodwill decides that offer as a probability:** the chance that a given
  bath of hers is followed by the offer is her goodwill toward the user,
  where it is positive. At goodwill 1 always; at 0.5 for half of her baths;
  at 0 or below never.

## 3. The user's actions

Each behaves as a naturism-group kind does, with one gate added.

| | `body_wash_together`, `hot_tub_together` |
|---|---|
| Group | naturism |
| Gate | a pair that is not romance-compatible is refused before the judge (`scope::pair_read`, so chemistry tier 5 reads as compatible). No tier gate. The card's `naturism` key is rolled once before the judge, as for every naturism action |
| A refusal | chemistry drops one tier: the default line. The two are not among the four bathing actions that drop bond, and the gate's refusal is not free |
| A chemistry drop | ends the event while it is under way (`ENDS_ON_CHEMISTRY_DROP`: the naturism kinds other than a shower and a bath, and the passion kind) |
| What she wears in a picture | nothing, as every naturism kind |
| In water | yes (`is_wet`): her period is handled as for every wet kind; her `sleep_together` ask waits while one is under way; either counts as having washed for her bath ask after sex |
| An `erotic` moment | no: the user's own shower and bath never were. Her reply is the group's |
| On a vehicle, on a date, in a cold war | as every together action |

## 4. Her offer to step it up

Two life-choice kinds, named as the actions are (as `fall_asleep_together`
names both an action and an ask of hers): `body_wash_together` and
`hot_tub_together`.

### 4.1 When she asks

After an evaluated turn, in `maybe_ask`, right after her bath ask's own
trigger. All of these hold:

- Her foreground is a `showering_together` or a `bathing_together` that the
  user's yes to her `bathe_together` ask placed, in this session. A shower
  offers `body_wash_together`, a bath `hot_tub_together`. A shower or a bath
  the user's own action placed offers nothing.
- The pair is romance-compatible by the session's recorded scopes, and no
  cold war is on, as for her bath ask.
- Her world has the kind (§6).
- **The draw.** One draw per bath, fixed by the bath event's id, so every
  turn of that bath reads the same draw (as the arrest reads a police
  event): she asks when the draw, uniform in [0, 1), is under her goodwill.
- No such offer was raised since that bath started, whatever its answer.
- The runway is clear, and the turn did not wake her.

Her state is not read *(author's call: the bath itself was asked in good
spirits minutes before)*.

### 4.2 The answer

| | |
|---|---|
| accept | the step-up event starts now for 30 minutes and takes the shower's or the bath's place; no cost |
| decline | nothing: no line drops, and what is under way stays as it is |
| a typed answer | `ignored`, as for every ask; nothing else |
| lapse | after 24 hours, as for every ask |

Her reply to an accept is an `erotic` moment, and carries her picture under
the bath ask's conditions (`image` on the request, the composer configured):
the two rules her bath ask's accept has, extended to these two kinds
*(author's call)*. A decline has neither.

No cooldown of its own: the once-per-bath rule and the bath ask's seven days
bound it.

## 5. What stays as it is

Her `bathe_together` ask (its trigger after sex together, its conditions,
the shower or bath it places, its free decline). The four bathing actions
that drop bond. Every other naturism kind. Goodwill's four existing rolls.

## 6. The author's calls

Each can be overturned without touching the rest.

- **Length:** 30 minutes each, as a shower and a bath.
- **Her world:** `hot_tub_together` needs a tub with water jets, so it fits
  the worlds a disco fits; elsewhere she
  refuses the user's action before the judge at no cost, as she does any kind
  her world lacks, and never offers it. `body_wash_together` fits wherever
  `bath_together` does.
- **`fear_heat`** does not read either kind: it reads a sauna, a hot spring
  and sunbathing, and not a bath.
- **Her state:** the default row of a together kind (`social` −0.10). No row
  of their own.
- **The draw reads goodwill at the turn**, not at the bath's start: over a
  30-minute bath it moves by a few hundredths at most.
- **The words.** In the forms the existing kinds and asks use:

  | | `body_wash_together` | `hot_tub_together` |
  |---|---|---|
  | The user's ask, as her reply reads it | 想和你一起洗泡泡浴，用身体帮彼此搓洗 | 想和你一起泡按摩浴缸 |
  | What she is doing | 和对方一起洗泡泡浴，用身体帮彼此搓洗 | 和对方一起泡按摩浴缸 |
  | Her offer | （你们正一起淋浴。你想更进一步，用自己的身体帮对方打上泡沫、慢慢搓洗。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。） | （你们正一起泡澡。你想换到按摩浴缸里，和对方一起泡在水流里。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。） |
  | The user said yes | （对方答应了，你现在用自己的身体帮对方打泡沫、搓洗。） | （对方答应了，你们现在一起泡在按摩浴缸的水流里。） |
  | The user said no | （对方没有答应，你们继续一起淋浴。） | （对方没有答应，你们继续一起泡澡。） |

  When the shower or bath is already over at the answer, the line is
  「（对方没有答应。）」.

  泡泡浴 alone can read as a foam bath; the clause after it says what the
  two do.

## 7. Approaches

- **A. Two kinds in the naturism group, a gate, and two asks of hers
  (picked).** The rules of §3 come from the group, from `is_wet` and from
  the existing gate function; her offer reuses the ask machinery and the
  arrest's fixed draw.
- **B. A flag on the shower and the bath** ("with a sexual meaning"), as
  `fkk` is a flag. Fewer kinds, but the refusal line, the gate, the list a
  chemistry drop ends and the words would all branch on a flag the event row
  does not carry.
- **C. The passion group.** Its replies are `erotic` moments, its picture
  reads an act, and it takes a bypass flag. The owner placed the two in the
  naturism group and took only its gate.

For her offer, a threshold on goodwill (ask whenever it is 0.3 or more) was
put to the owner beside the probability; the owner picked the probability,
which is how goodwill is used everywhere else.

## 8. Wire and compatibility

- Two more values of the turn's `action.type`, two more event kinds, two
  more life-choice kinds. A caller that never sends the actions sees no
  change from them; a caller must know the two life-choice kinds to show her
  offer, as it must any kind.
- No migration. A rollback to the previous image reads a stored row of
  either event kind as an unknown kind and skips it; a stored life choice of
  either kind is a row that image cannot parse, so before a rollback delete
  the pending ones (`DELETE FROM engine.life_choices WHERE kind IN
  ('body_wash_together', 'hot_tub_together')`), as the guide for the romantic
  kinds says of its own.

## 9. Delivery

One pull request at a time: the user's two actions and their kinds; her two
offers; then the docs (the action tables and counts in
`docs/api-reference.md`, the group tables and the life-choices chapter in
`docs/life-events-needs.md`, their `zh` versions, the migration guide). The
downstream client's two buttons and two ask kinds are an issue on its
repository.

## 10. Testing

Left to the builder, with these the design depends on:

- Each action parses, places its kind for 30 minutes, is in the naturism
  group, and is in the lists pinned to the group and to `is_wet`.
- The gate: a pair that is not compatible is refused before the judge and
  chemistry drops; at chemistry tier 5 it reaches the judge; a compatible
  pair reaches the judge.
- A refusal of either drops chemistry alone; a refusal of a shower, a bath,
  a hot spring or a sauna still drops bond alone.
- A chemistry drop ends each of the two under way, and does not end a shower
  or a bath.
- `hot_tub_together` in a world it does not fit is refused at no cost,
  and never offered.
- Her offer: raised during a shower or bath her own ask placed, with a draw
  under her goodwill; not with a draw over it; not at goodwill 0 or below;
  not for a shower the user's action placed; once per bath; the right kind
  for a shower and for a bath.
- Accepting it replaces the event and costs nothing; declining it leaves the
  bath running and drops no line; the accept's reply carries a picture under
  the same conditions as the bath ask's.
