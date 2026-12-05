# Migrating to v2.9.5: the sauna's ladder, a pair at chemistry tier 5, and fkk on ask_wear

**Applies to:**
- every deployment, for two changes that hold before any client sends anything new (below): what she wears in a sauna, and what a pair that is not romance-compatible gets at chemistry tier 5;
- clients that list the `ask_wear` styles, send `fkk`, or match the text of its `422`;
- crate users who call `pde::romance_ruled_out` or `pde::together_ruled_out`, match on `WearStyle`, or dress a picture from a pair's scope.

This change adds no migration, config key, route, frame, event kind or card key. One `ask_wear` style, `yukata`. The `fkk` key is valid on `ask_wear` as well as on together actions. The sauna dresses her by a ladder. A pair that is not romance-compatible is read as a compatible pair at chemistry tier 3 once its chemistry is at tier 5, by what the user starts.
**Design:** [`2026-12-05-sauna-ladder-and-ask-wear-fkk-design.md`](../superpowers/specs/2026-12-05-sauna-ladder-and-ask-wear-fkk-design.md)

The other notes for this release are [fkk on together actions and five actions in the thrill group](v2-9-5-fkk-and-thrill-moves.md) and [one set of facts per turn](v2-9-5-turn-facts-and-scene-state.md).

The rules are in:
- [a pair at chemistry tier 5](../life-events-needs.md#a-pair-at-chemistry-tier-5) and [what she wears in the water](../life-events-needs.md#what-she-wears-in-the-water);
- [asking her to change](../life-events-needs.md#asking-her-to-change) and [when she changed first](../life-events-needs.md#when-she-changed-first);
- [the send route](../api-reference.md#post-compchatsession_idmessagestream).

## What users will notice

- **The sauna has a ladder.** Her picture and her reply's outfit line in a `sauna_together` follow the pair and the chemistry tier, where a romance-compatible pair always got the loose towel and any other pair the towel:

  | chemistry | romance-compatible | not romance-compatible |
  |---|---|---|
  | tier 1 | a bathrobe | a bathrobe |
  | tier 2 | a towel | a bathrobe |
  | tiers 3 and 4 | a loose towel | a towel |
  | tier 5 | nothing on | a loose towel |

  So a compatible pair below tier 3 is dressed more than before, and at tier 5 she is naked; a pair that is not compatible wears a bathrobe below tier 3. A towel, a bathrobe or a swimsuit she changed into just before still wins over the ladder.
- **A pair that is not romance-compatible, at chemistry tier 5 (0.90 and above), is treated as a compatible pair at tier 3** in what the user starts. Such a pair was refused before the judge on `sex_together` (without `ignore_orientation`), `strip`, `ask_strip`, the passion gestures and an `ask_wear` of `lingerie` or `sexy_pajamas`; at tier 5 the judge now decides. An accepted `ask_strip` goes as far as tier 3's rung. In a swim, a scuba dive, a surf or a hot spring she wears the compatible tier-3 swimsuit (a bandeau bikini or swim trunks, the navy one-piece for a virgin) where she wore the plain one-piece or board shorts; the towel she is asked into, and a hot spring's towel, is loose; and `fkk` half undresses her where it was ignored. Below tier 5 nothing changes for such a pair. What she starts herself (her own `strip` and `streaking`, her romantic choices, her asks to bed and to bathe, the `erotic` tone) still reads the scopes alone.
- **They can ask her into a yukata.** One more `ask_wear` style; she keeps it on into a hot spring or a sauna, as a bathrobe.
- **They can ask for an outfit half undressed.** `"fkk": true` on an `ask_wear`. A romance-compatible pair, or one at chemistry tier 5, gets the outfit she changes into loosened and half hanging, in her reply and in that turn's picture; for any other pair, and on `topless`, the key is ignored. It lasts that turn: afterwards she wears the outfit itself.

## Clients

1. **The style.** `{"type": "ask_wear", "style": "yukata"}`: 日式浴衣, general group. A client that lists or labels the styles adds it.
2. **The key.** `{"type": "ask_wear", "style": "maid", "fkk": true}`, with or without a style. `false` reads as absent. The key is stored and returned as on a together action: beside the action in the user row's `metadata.action`, only when `true`, and both history routes return it.
3. **The `422`.** `fkk` on an action that is neither a together action nor `ask_wear` is still refused before the stream, and the `message` now reads `action.fkk is only for together actions and ask_wear`.
4. **Mature content.** A client that shows or hides the passion actions by the pair's scopes should know that the engine no longer refuses them for a pair that is not romance-compatible once its chemistry is at tier 5, and that a sauna picture can be naked for a compatible pair at tier 5. `sex_together`'s `ignore_orientation` works as before.
5. Nothing else changes: the routes, the frames and the other fields are as they were.

## Deployments

Nothing to run for this change: no migration and no config key. The same release's [one set of facts per turn](v2-9-5-turn-facts-and-scene-state.md) carries migration `0093`: run `migrate` before the new image starts, as that guide says.

- **Both behaviour changes are live from the first turn** on the new image, for every pair, whatever the client sends: a sauna under way is dressed by the ladder from its next picture, and a pair that is not compatible at chemistry tier 5 is read as above. Neither has a config key.
- **Audit.** A sauna picture's `inputs.clothing` holds the ladder's line (`身上只穿着一件浴袍`, `身上只裹着一条浴巾`, `身上只松松地裹着一条浴巾` or `什么都没穿`) with `clothing_source` `engine`. An `ask_wear` with `fkk` records the outfit alone in `inputs.clothing` and as her stored outfit, never the half-undressed line; `inputs.wear` is the style as before.
- **The composer prompt.** The half-undressed line an `ask_wear` with `fkk` writes is the one [the fkk guide](v2-9-5-fkk-and-thrill-moves.md#deployments) describes; a deployment with its own composer `filter_prompt` needs the same one sentence and no other.

### Rolling back

Redeploy the previous image; there is nothing to undo in the database. On the previous image:

- **The sauna wears its two towels again**, and a pair that is not romance-compatible is refused before the judge and dressed as not compatible at every chemistry.
- **A stored `ask_wear` of `yukata` does not parse**, as any style the image does not know: the history routes drop the action from the row and the prompts read the message without it. A picture whose `inputs.wear` is `yukata` is not kept into the water. A client that sends the style is refused.
- **`fkk` on `ask_wear` is ignored**: the ask is the plain one, and a stored `fkk` stays on its row, unread.

## Crate users

- `eros_engine_core::pde::romance_ruled_out(event, chemistry)` and `together_ruled_out(event, machine, chemistry)` take the turn's chemistry score as a last argument: neither rules an action out for the pair's scope at chemistry tier 5.
- New in `eros_engine_core::scope`: `PairRead { compatible, chemistry }` with `tier()`, and `pair_read(affinity_scope, chemistry)`, the pair as what the user starts reads it. New in `eros_engine_core::affinity`: `tier_floor(tier)`, the lowest score of a tier.
- `eros_engine_core::types::WearStyle` gains `Yukata` (wire `yukata`); an exhaustive match adds the arm. `WearStyle::kept_in` keeps it where it keeps `Bathrobe`.
- `UserAction::fkk_undress(fkk, romance_compatible)` answers `Some(Undress::Half)` for an `AskWear` whose style is not `Topless`, from a compatible pair; pass `pair_read(..).compatible` to get the tier-5 rule.
