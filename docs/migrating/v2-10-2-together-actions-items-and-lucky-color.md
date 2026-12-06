# Migrating to v2.10.2: `give` drops `cash`; new together actions, dance styles, items, outfits, habit keys and a lucky colour

**Applies to:**
- clients that send a `give` of `cash` (the one breaking change);
- clients that list the `give` items, the action types, the dance or outfit styles, or the event kinds;
- downstreams that author character cards;
- deployments with their own wardrobe steward `filter_prompt` (one line);
- crate users who match on `UserAction`, `EventKind`, `GivenItem`, `DanceStyle` or `WearStyle`, or build `Habits` by hand.

No migration, route, frame or config key. A `give` of `cash` is refused: `tip` is the action that hands her money. The rest is additive: seven together actions with seven event kinds, thirteen dance styles, eight `give` items, three `ask_wear` styles, and character card 1.4 with two habit keys and a `lucky_color` key, which the reply prompt and the wardrobe steward read. With no client sending the new values and no card carrying the new keys, every prompt and every request but a `give` of `cash` is what it was.

**Design:** [`2026-12-06-together-actions-dances-items-habits-and-lucky-color-design.md`](../superpowers/specs/2026-12-06-together-actions-dances-items-habits-and-lucky-color-design.md)

The rules are in:
- [the send route](../api-reference.md#post-compchatsession_idmessagestream) (the actions, the items, the styles and the `cash` 422);
- [gives move needs](../life-events-needs.md#gives-move-needs), [persona settings](../life-events-needs.md#persona-settings), [dance styles](../life-events-needs.md#dance-styles), [asking her to change](../life-events-needs.md#asking-her-to-change), [the together-action groups](../life-events-needs.md#together-action-groups), [what she wears in the water](../life-events-needs.md#what-she-wears-in-the-water) and [her world](../life-events-needs.md#her-world);
- [refused actions](../affinity-model.md#refused-actions), [the wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) and [the character card](../eros-character/eros-character-v1.4.md).

## Breaking: `give` no longer takes `cash`

`{"type": "give", "item": "cash"}` is refused before the stream, on the stream and the async send routes: `422 unprocessable`, `message` `action.item cash is not accepted; use tip`, `user_message` `动作无效`. Send `{"type": "tip", "amount_usd": …}` instead. A tip differs from a give in what a refusal costs: a refused `tip` drops no line, where a refused `give` drops bond.

`cash` stays in the schema's `give` item enum, because the history routes still return a stored give of it as it was stored. An async turn queued with a `give` of `cash` before the upgrade and driven after it runs as a plain message: the worker drops an action that no longer converts.

## What users will notice

- **Seven more things to do together.** Going to a disco, rock climbing and eating magic mushrooms are thrill actions: a refusal drops bond, and the card's `risky` key rolls on them before the judge. Sunbathing, viewing a house, eating hot pot and riding a high-speed train are general: a refusal drops chemistry. Each places an event of its own: the disco, the climb, the mushrooms and the train for 2–3 hours, the other three for an hour. Her replies and pictures read the event as they read any together event.
- **Three of them only in a modern world.** A persona whose `setting` is `fantasy` refuses the disco, the house viewing and the train before the judge, and the refusal drops no line, as with `cycle_together`.
- **Sunbathing dresses her as a swim does**, by the swimsuit ladder, and keeps a swimsuit or a towel she has just changed into. It is dry: no period roll, and it does not hold back her bath or sleep asks.
- **Hot pot is a meal.** It counts as one dish for her needs and the lingering effect. With `hotpot` set to `false` on her card, or `diet` set to `true`, she turns it down two times in three whatever the judge says; `gluttony` does not decide it.
- **Thirteen more dance styles**: disco, street, breaking, popping, locking, waacking, voguing, krump, shuffle, hula, Turkish, taike and belly dance.
- **More things to hand her.** An ice treat lingers for a few turns and moves her needs as a dessert does. A bicycle, a sports car, an off-road vehicle, a truck, a necklace, a handbag and a book are valuables: they move nothing and do not linger.
- **Three more outfits to ask for.** Clothes made of leaves are in the naturism group: the card's `naturism` key rolls on the ask, the reply is emotional, and a refusal drops chemistry. A ninja outfit and a samurai outfit are general.
- **Nothing from the cards until they opt in.** `hotpot` and `ice` set to `true` are things she craves: her craving comes back sooner, and when it is high she may say she wants hot pot or something cold. `ice` set to `false` makes her turn down an ice treat two times in three. A `lucky_color` is said in her reply prompt after her identity, and the wardrobe steward favours it.

## Clients

1. **Stop sending `give` with `cash`** (above).
2. **Eight items.** `give` accepts `item: "ice_treat"` (unit 份) as a consumable, with the same `name` and `quantity` as any consumable, and the valuables `bicycle` (辆), `sports_car` (辆), `off_road_vehicle` (辆), `truck` (辆), `necklace` (条), `handbag` (个) and `book` (本). The `body_state` frame and the effects route may carry `ice_treat`, and they carry an accepted `hotpot_together` as one unnamed `cuisine` (`{"item": "cuisine", "quantity": 1}`).
3. **Seven action types**, none with a field: `disco_together`, `rock_climb_together`, `mushroom_together`, `sunbathe_together`, `view_house_together`, `hotpot_together` and `high_speed_rail_together`. Each places an event of a new kind: `disco_together`, `rock_climbing_together`, `eating_mushrooms_together`, `sunbathing_together`, `house_viewing_together`, `eating_hotpot_together` and `on_high_speed_rail_together`. Add their labels to the event catalog; the event's `message_id` points at the user's message that asked, as for every together kind. None can be drawn, so none is valid in a `kinds` filter. A client that groups the action types moves the first three to thrill and the other four to general. None has a naturism counterpart, so `fkk` on any of them puts both of them naked, for any pair.
4. **Dance styles.** `ask_dancing`, `dance_together` and `dance_naked_together` accept 13 more `style` values: `disco`, `street`, `breaking`, `popping`, `locking`, `waacking`, `voguing`, `krump`, `shuffle`, `hula`, `turkish`, `taike` and `belly`. That makes 36 named styles, plus `custom`.
5. **Outfit styles.** `ask_wear` accepts `leaves` (naturism group), `ninja` and `samurai` (general group). That makes 33 fixed styles, plus `custom`.
6. **Cards.** `spec_version` `"1.4"` is accepted beside `"1"`, `"1.1"`, `"1.2"` and `"1.3"`, on the BYOC routes and the genome write routes, and all are read the same way. `hotpot` and `ice` are booleans under `art_metadata`; any other value reads as unset. `lucky_color` is a string, trimmed; blank, or any other type, reads as absent.
7. Nothing else changes: the frames, the routes and the other fields are as they were.

## Deployments

Nothing to run: no migration and no config key. Deploy the image as for any release.

- **The wardrobe steward reads the lucky colour.** When the card has `lucky_color`, the steward's payload gains a `[幸运色]` section right after `[穿搭设定]`. The shipped example `filter_prompt` (in `examples/model_config.toml` and `examples/model_config.d/decision.toml`) names it in its first line and gains one line for it:

  ```
  #你是角色的"服装管家"。读她的外观、穿搭设定、幸运色、衣柜、上次穿着、此刻所在或刚才所在、此刻状态、时间和最近的对话,
  ```

  ```
  #  有 [幸运色] 时她偏爱这个颜色,合适的时候让一件衣服或配饰用上它,不必每次都用;
  ```

  The new line sits right after the `[穿搭设定]` line. A deployment with its own steward `filter_prompt` should make the same two changes; without them the steward still receives the section, but is told nothing about it.
- **The reply prompt.** A card with `lucky_color` adds `你的幸运色是{lucky_color}。` after the origin sentence of her identity, in a 1:1 turn, a group speaker's turn and a message she sends on her own, BYOC included. The voice prompt, the judge, the image composer, the scene tasks and life events do not read it.
- **Review the cards before you set the habit keys.** Three or more habit keys set to `true` (`hotpot` and `ice` now count with the other eight) put her craving on its fastest pace.
- **The story director** reads the seven new kinds.
- **Audit.** A picture whose steward payload carried `[幸运色]` records it in `engine.chat_images_events` as `inputs.wardrobe.lucky_color`. A query that reads `inputs` key by key needs no change.

### Rolling back

Redeploy the previous image; there is nothing to undo in the database. On the previous image:

- **A `give` of `cash` is accepted again.**
- **A stored turn whose action the previous image does not know comes back without it.** The history routes drop a stored action that does not parse and return the message itself. That covers one of the seven new action types and a `give` of one of the eight new items. A dance or an `ask_wear` with one of the new styles still comes back with its `style` as stored, since the history view keeps `style` as text.
- **An event of one of the seven new kinds does not read.** The previous image skips an event row whose kind it does not know, wherever it reads one. None of them lasts more than three hours: stop placing them before you roll back, or let them end.
- **An async turn queued by this release with a new action type or item, and driven by the previous image, runs as a plain turn**, with none of its queued parameters, because they no longer parse. Let the queue drain before you roll back.
- **Cards.** A card that says `"spec_version": "1.4"` is refused. `hotpot`, `ice` and `lucky_color` on a card of an earlier version are ignored.

## Crate users

- `eros_engine_core::types::UserAction` gains the unit variants `DiscoTogether`, `RockClimbTogether`, `MushroomTogether`, `SunbatheTogether`, `ViewHouseTogether`, `HotpotTogether` and `HighSpeedRailTogether`; an exhaustive `match` adds the arms. `UserAction::consumed()` returns `(GivenItem::Cuisine, 1)` for `HotpotTogether`.
- `eros_engine_core::events::EventKind` gains `DiscoTogether`, `RockClimbingTogether`, `EatingMushroomsTogether`, `SunbathingTogether`, `HouseViewingTogether`, `EatingHotpotTogether` and `OnHighSpeedRailTogether`; `SPECIAL` grows from 46 to 53. `together_group()` returns `Thrill` for the first three and `General` for the other four. `fits(Setting::Fantasy)` is `false` for the disco, the house viewing and the train.
- `eros_engine_core::types::GivenItem` gains `IceTreat`, `Bicycle`, `SportsCar`, `OffRoadVehicle`, `Truck`, `Necklace`, `Handbag` and `Book`. `Cash` stays.
- `eros_engine_core::types::DanceStyle` gains `Disco`, `Street`, `Breaking`, `Popping`, `Locking`, `Waacking`, `Voguing`, `Krump`, `Shuffle`, `Hula`, `Turkish`, `Taike` and `Belly` (`ALL` has 37 with `Custom`). `WearStyle` gains `Leaves`, `Ninja` and `Samurai` (`ALL` has 34); `Leaves` is in the naturism group, and `kept_in(SunbathingTogether)` is `true` for `Swimsuit` and `Towel`.
- `eros_engine_core::needs::Habits` gains `hotpot` and `ice` (each `Option<bool>`): a struct literal adds the fields or `..Habits::default()`. `count_true()` counts them. `uses(GivenItem::IceTreat)` reads `ice`, and `rolls_on` treats an ice treat as food for `diet`. The new `Habits::rolls_on_action(&action)` says whether an action takes the habit roll: a `HotpotTogether` on `hotpot` and `diet`, never `gluttony`, and any other action as a give of what `consumed()` returns. The PDE habit roll reads it.
- The server crate's `GivenItemDto` gains the eight items, and `UserActionDto::to_core()` refuses `Cash` with `action.item cash is not accepted; use tip`.
