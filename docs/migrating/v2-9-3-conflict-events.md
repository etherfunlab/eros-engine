# Migrating to v2.9.3: conflict events by target

**Applies to:**
- callers of `POST /v2/comp/session/{session_id}/events` that list kinds in `kinds` (a list, `allow` or `disallow`);
- clients that keep their own catalog of kinds (labels, icons, categories), or that generate their types from `openapi.json`;
- personas whose `art_metadata.prefer_events` names `got_hit`;
- cards that set `employed`, `outdoorsy` or `moody`, and callers that disallow the kinds that assume someone above her;
- deployments with `tones.emotional` above 0;
- crate users who match on `EventKind` or build `PersonaTraits`.

No migration, no config key, no route, no frame, no field. Four kinds are deleted: `quarrel`, `scolded_superior`, `hit_someone` and `got_hit`. Twelve are added, each naming who the other side is, so 78 kinds are drawable (70 before). A request that names a deleted kind in `kinds` answers `422`, so such a caller must change before the new image serves.
**Design:** [`2026-12-04-conflict-events-by-target-design.md`](../superpowers/specs/2026-12-04-conflict-events-by-target-design.md)

The other notes for this release are [the scene director and the scene secretary](v2-9-3-scene-director.md) and [asking her to change clothes](v2-9-3-ask-wear.md).

The twelve new kinds are `want_quarrel`, `want_quarrel_stranger`, `want_quarrel_superior`, `want_quarrel_client`, `scolded_by_stranger`, `scolded_by_client`, `hit_stranger`, `hit_superior`, `hit_client`, `got_hit_by_stranger`, `got_hit_by_superior` and `got_hit_by_client`; `scolded_by_superior` and `got_bumped` stay. The `got_hit_by_*` kinds are `mid`, the rest `short`. The rules are in:
- [conflict, by target](../life-events-needs.md#conflict-by-target), [the persona settings](../life-events-needs.md#persona-settings) and [outdoors or in](../life-events-needs.md#outdoors-or-in);
- [the kind table](../api-reference.md#post-v2compsessionsession_idevents) and [how she tells it](../life-events-needs.md#how-she-tells-it).

## What users will notice

- **A conflict says who it is with.** She wants to quarrel with the user (`want_quarrel`), with a stranger, with someone above her or with a client; she is told off by a stranger, someone above her or a client; she hits one of the three, or is hit by one of the three. Wanting to quarrel has not happened yet: she is holding it in. The other three families have happened. A quarrel with the user has no intimacy gate and changes no affinity of its own; her message opens it and the user's replies are judged as on any turn.
- **Every conflict message is `emotional`.** With `tones.emotional` above 0, 25 kinds are told that way (16 before): the thirteen conflict kinds, `got_bumped`, which is new to the list, and the eleven others as they were.
- **A moody persona gets into more conflicts.** `art_metadata.moody` (already read by the tone draw) weighs the thirteen conflict kinds within their category: `true` ×3, `false` ×⅓, absent or not a boolean ×1. `got_bumped` is an accident and is not weighed.
- **A `fantasy` persona draws the superior and client kinds too.** All twelve new kinds fit both worlds; `scolded_superior` was `modern`-only. Telling off someone above her has nothing in its place: `want_quarrel_superior` and `hit_superior` cover a clash with someone above her, in both worlds.
- **Hospital rules out more.** In hospital or after surgery, `want_quarrel_stranger`, `scolded_by_stranger`, the three `hit_*` and the three `got_hit_by_*` are not drawn.
- **How often conflict comes up shifts for a card that sets `employed` or `outdoorsy`.** Each family splits the weight of its old kind across its targets, so a card with neither key set, and no `moody`, sees the same total: 1 for wanting to quarrel and for being told off, ½ for hitting and for being hit. But `employed` reaches only the superior and client kinds (it also weighs `temp_work` and `business_trip`), and `outdoorsy` only the stranger kinds (outdoor) and the superior and client kinds (indoor), so the total moves for a card that sets them. With `outdoorsy` neutral:

  | family | `free` | `part_time` | `full_time` |
  |---|---|---|---|
  | wanting to quarrel (was `quarrel`, 1) | 0.67 | 1 | 2 |
  | being told off (was `scolded_by_superior`, 1 × the `employed` factor) | 0.56 | 1 | 2.33 |
  | hitting (was `hit_someone`, ½) | 0.28 | 0.5 | 1.17 |
  | being hit (was `got_hit`, ½) | 0.28 | 0.5 | 1.17 |

  A `full_time` card's wanting to quarrel, hitting and being hit about double (×2 to ×2.3); a `free` card's come to between a half and two thirds. Being told off moves the other way for the same cards, because `scolded_by_superior` was already weighed by `employed`: a `full_time` card's total is about a fifth lower than its old 3, a `free` card's about two thirds higher than its old ⅓. `outdoorsy` moves each family too: with `employed` at `part_time`, an `outdoor` card's families come to 1.2 times the table's, an `indoor` card's to 1.8 to 2.1 times. Being told off was already weighed by `outdoorsy` as an indoor kind, so an `indoor` card's old weight for it was 3 and an `outdoor` card's a third. Cooldowns stay per kind, so two targets of one family can come up inside one cooldown. `scolded_superior` (½, `modern` only, weighed by `employed`) leaves with nothing in its place, so a `modern` card's `short` kinds lose that weight and each of the others comes up a little more often.

## Clients

1. **Drop the four from every `kinds` list, before the upgrade.** A request naming `quarrel`, `scolded_superior`, `hit_someone` or `got_hit`, in a list, `allow` or `disallow`, fails with `422` on the new image. A list without them works against both images. A list that names one of the twelve answers `422` on the previous image.
2. **Update your own catalog** (labels, icons, categories): add the twelve, drop the four. A client generated from `openapi.json` regenerates: `EventKindDto` loses four values and gains twelve. Either deploy order is safe: a client that drops kinds it does not know shows no event for one the other image still draws, and an unused catalog entry is harmless.
3. **`prefer_events` naming `got_hit`** is ignored; the persona's other preferred kinds still count. Name one or more of `got_hit_by_stranger`, `got_hit_by_superior` and `got_hit_by_client` instead (`prefer_events` weighs `mid` kinds only).
4. **Callers that disallow the kinds that assume someone above her** add the new ones: `want_quarrel_superior`, `scolded_by_superior`, `hit_superior` and `got_hit_by_superior` assume it, and `want_quarrel_client`, `scolded_by_client`, `hit_client` and `got_hit_by_client` assume she has clients. A caller that disallowed `scolded_by_superior` and `scolded_superior` for a persona with no one above her now disallows the four superior kinds, and the four client kinds for a persona with no clients.
5. Nothing else changes: the routes, the frames and the other fields are as they were. Each event object carries the new `kind` and its `category`, and its message carries the kind's cue as ever.

## What to check

- **A stored row of a deleted kind reads as no event.** One under way at the upgrade drops out of `…/effects` and no longer holds back the draw; the message it sent stays in the chat. Stored rows need nothing.
- **A `moody` card in a deployment with the tone on** gets both effects of the key: more `emotional` everyday replies, and more conflict events, each told `emotional`.

## Deployments

Nothing to run: no migration and no config key. Deploy the image as for any release. The messages the new kinds send are generated as an `emotional` message when `tones.emotional` is above 0 and as the default event message otherwise; no call is added. The kind's label reaches the judge's `[近期事件]` line, the reply's `正在经历` line and the composer's `[此刻状态]`: 想跟对方吵架, 想跟路人吵架, 想跟上级吵架, 想跟客户吵架, 被路人骂了, 被客户骂了, 打了路人, 打了上级, 打了客户, 被路人打了, 被上级打了, 被客户打了 (`scolded_by_superior` stays 被上级骂了).

### Rolling back

Redeploy the previous image; there is nothing to undo in the database. On the previous image:

- **A row of a new kind reads as no event**, as any kind the image does not know: it drops out of `…/effects` and does not hold back the draw, and the message it sent stays in the chat. A `kinds` list that names a new kind is refused with `422`. The four old kinds are drawn again, and `moody` weighs no event; the tone draw still reads it.
- **Rows the previous image writes of the four old kinds** read as no event once you roll forward again. Restore any `kinds` list that named them only if you need them on the old image.

## Crate users

- `eros_engine_core::events::EventKind` loses `Quarrel`, `ScoldedSuperior`, `HitSomeone` and `GotHit`, and gains `WantQuarrel`, `WantQuarrelStranger`, `WantQuarrelSuperior`, `WantQuarrelClient`, `ScoldedByStranger`, `ScoldedByClient`, `HitStranger`, `HitSuperior`, `HitClient`, `GotHitByStranger`, `GotHitBySuperior` and `GotHitByClient`. `EventKind::ALL` is `[EventKind; 78]`; an exhaustive `match` swaps the arms, and `EventKind::parse` returns `None` for the four old names. `EventKind::speaks_emotionally()` is true for the thirteen conflict kinds and `got_bumped`.
- `eros_engine_core::events::PersonaTraits` gains `moody: Option<bool>`; a struct literal adds the field, and `..Default::default()` reads as unset.
- `eros_engine_server::routes::session_events::EventKindDto` follows `EventKind`.
