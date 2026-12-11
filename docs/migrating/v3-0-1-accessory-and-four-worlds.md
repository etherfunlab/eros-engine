# Migrating to v3.0.1: `ask_wear_accessory`, four worlds removed, and character card 1.7.1

**Applies to:**
- clients that offer the user's actions, or list the worlds;
- downstreams that author character cards, or hold cards that name `edo`, `great_leap`, `late_qing` or `war_torn`;
- deployments with their own `filter_prompt` for the wardrobe steward or the image composer;
- crate users who match on `UserAction` or `Setting`.

No migration, route, frame or config key. A new user action, `ask_wear_accessory`, asks her to put on a mask, a necklace, earrings or lipstick over what she wears. `art_metadata.setting` breaks against v3.0.0: four world keys are gone and read as an unknown key does, which leaves eighty-five worlds, sixty-six places and nineteen premises. Character card 1.7.1 differs from 1.7 by that world list alone.

**Design:** [`2026-12-11-ask-wear-accessory-four-worlds-removed-and-card-v1-7-1-design.md`](../superpowers/specs/2026-12-11-ask-wear-accessory-four-worlds-removed-and-card-v1-7-1-design.md)

The rules are in:
- [asking her to put something on](../life-events-needs.md#asking-her-to-put-something-on) and [the send route](../api-reference.md#post-compchatsession_idmessagestream) (the action, its field, its `422`s);
- [the wardrobe steward](../model-config.md#taskspde_wardrobe--the-wardrobe-steward-opt-in) and [the picture's audit row](../llm-audit.md#enginechat_images_events);
- [the character card](../eros-character/eros-character-v1.7.1.md#the-worlds) and [her world](../life-events-needs.md#her-world).

## `ask_wear_accessory`

```json
{ "type": "ask_wear_accessory", "accessory": "necklace" }
```

| `accessory` | Her words | On her |
|---|---|---|
| `mask` | 口罩 | 戴着口罩 |
| `necklace` | 项链 | 戴着项链 |
| `earrings` | 耳环 | 戴着耳环 |
| `lipstick` | 口红 | 涂着口红 |

- **The ask.** It is in the general group: no card key rolls it, no world refuses it (`unclothed` and the three clothing rules included), and a refusal drops chemistry one tier. The judge reads `想让你戴上项链（accept：戴上；refuse：不戴）`, and for lipstick `涂上` and `不涂`. It places no event, and she need not own the thing.
- **Accepted.** With image capability the turn comes back as her picture. With or without a picture, her clothing this turn is a base followed by the accessory, `女仆装，戴着项链`. The base is the first that is set of: the engine's clothing for the turn, her stored outfit from the last 45 minutes, the judge's `clothing`, and the wardrobe steward's answer. Over her stored outfit the steward is not asked, so her clothes do not change. A base that already has the words is left as it is; with no base no line is written.
- **Afterwards.** The picture stores the line as her outfit as any picture does, so whatever carries her outfit later carries the accessory. A second accessory goes after the first; an `ask_wear` replaces the whole line. An accessory over the engine's clothing for an event (the water, a naked event, sex, a world without clothes) is in that turn only, and a turn without a picture stores nothing.
- **The `422`s.** `action.accessory is required for ask_wear_accessory`; `action.accessory is only for ask_wear_accessory`; `action.name is not for ask_wear_accessory`; `style` and `fkk` on it get the messages they get on any action that does not take them; a non-blank `outfit` is `action ask_wear_accessory takes no outfit`, and a blank one reads as absent. An `accessory` outside the four is a body that does not parse.

## The four keys that went

A key that went is an unknown key, as in v3.0.0: a card that still writes it reads as `modern`, has no world in the scene tasks' `[角色]` line and carries no `world` in the World system's payloads. In an array it is dropped and the other members stand. There is no alias.

| Key | Write instead |
|---|---|
| `edo` | `ancient`, and the shogunate in the card's text; `renaissance` has the list `edo` had |
| `late_qing` | `upheaval`, and the dynasty's last years in the card's text; `industrial_revolution` has the list `late_qing` had |
| `great_leap` | `communist_utopia` or `upheaval`, and the years in the card's text |
| `war_torn` | `wartime_spy`, and the war in the card's text; it has `war_torn`'s list without `on_a_carriage` |

The `modern` class now has seventeen places and the `fantasy` class thirty-three. The other eighty-five worlds keep their list, their line and their rules.

## Clients

1. **The action.** Offer `ask_wear_accessory` with the four values. It needs no gate on the client: nothing refuses it before the judge.
2. **The world list.** Offer the eighty-five keys of [the character card](../eros-character/eros-character-v1.7.1.md#the-worlds), and take the four out of any picker.
3. **Cards you hold.** Rewrite every card whose `setting` names one of the four, by the table above. A sealed BYOC card is rewritten and sealed again by whoever seals it.
4. **Cards.** `spec_version` `"1.7.1"` is accepted beside `"1"` through `"1.7"`, on the BYOC routes and the genome write routes, and all are read the same way, with 1.7.1's world list.
5. Nothing else changes: the frames, the routes and the other fields are as they were. The history routes return `accessory` as sent.

## Deployments

Nothing to run: no migration and no config key.

1. **Find the stored genomes that name a key that went**, alone or in an array, before the new image serves:

   ```sql
   SELECT id, name, art_metadata->'setting' AS setting
   FROM engine.persona_genomes
   WHERE art_metadata->'setting' ?| array['edo', 'great_leap', 'late_qing', 'war_torn'];
   ```

   Rewrite them by the table above. Left as they are, a lone key reads as `modern`: the persona draws `modern`'s life events and names no world to the scene tasks or the World system.
2. **Your own prompts.** On the picture of an accepted `ask_wear_accessory`, `[此刻状态]` ends with `刚戴上对方想看的项链，正在给对方看` (`刚涂上对方想看的口红` for lipstick), for the composer and the steward, and `[此刻穿着]` already holds the accessory. The steward's payload has no `[对方想让她换上]` on that picture. A custom `filter_prompt` needs no new line.
3. **The audit row.** The picture's `chat_images_events` row records the accessory as `inputs.accessory`; over her stored outfit it keeps that outfit's `clothing_source` and `wear`.

### Rolling back

Redeploy the previous image; there is nothing to undo in the database. On the previous image:

- **`ask_wear_accessory` is rejected** with a `422`. A stored turn that carries one comes back from the history routes without its action: they drop a stored action that does not parse and return the message itself.
- **An async turn queued by this release with an `ask_wear_accessory`, and driven by the previous image, runs as a plain turn**, with none of its queued parameters. Let the queue drain before you roll back.
- **A stored outfit with an accessory's words** stays as text and is read as any outfit line.
- **`spec_version` `"1.7.1"` is refused**, on the BYOC routes and the genome write routes. A stored genome is not affected. A sealed BYOC card that says `"1.7.1"` is refused on every request until the client seals it with an earlier version.
- **The four keys read as worlds again.** A card rewritten by the table above reads its new world on either image.

## Crate users

In `eros-engine-core`:
- `types::UserAction` gains `AskWearAccessory { accessory: Accessory }`, in the general group, and `UserAction::accessory`. An exhaustive `match` gains an arm.
- `types::Accessory` is new: `Mask`, `Necklace`, `Earrings`, `Lipstick`, with `ALL`, `as_str`, `parse`, `zh`, `worn` and `verb`.
- `events::Setting` loses `Edo`, `GreatLeap`, `LateQing` and `WarTorn`; `Setting::ALL` shrinks from 89 to 85.

The server crate's action DTO gains `accessory` and the `ask_wear_accessory` type, and `AccessoryDto` is new.
