# Migrating to v2.11.1: Affinity 5.1, negative tiers

**Applies to:**
- deployments (one migration, and an image swap that must follow it at once);
- clients that read affinity snapshots, history rows or `state_after`;
- crate users who match on `BondLabel` or `ChemistryLabel`, or call `tier_drop_target`, `from_tier`, `rank` or `composed_relation`.

Migration `0097` must run before the new image serves, and every machine still on the previous image must be replaced right after it. No field is added or removed, but values leave their old ranges: the bond and chemistry lines, and their four axes, can go below zero; `bond_tier` and `chem_tier` can be negative; and three label keys and seventeen composed-relation keys are new.
**Design:** [`2026-12-08-affinity-51-design.md`](../superpowers/specs/2026-12-08-affinity-51-design.md)

The other notes for this release are [character card 1.6, cooking, treats and meal invitations](v2-11-1-card-1-6.md).

Below zero, bond has three tiers and chemistry two, numbered −1, −2 and −3 with no tier 0. The rules are in:
- [tiers and labels](../affinity-model.md#tiers-and-labels), [refused actions](../affinity-model.md#refused-actions), [the composed relation](../affinity-model.md#the-composed-relation) and [`[relationship]`](../affinity-model.md#relationship);
- [the affinity snapshot](../api-reference.md#get-bffv1compaffinitysession_id).

## What users will notice

- **A refusal can cross zero.** A refused action used to stop a line at tier 1. Now a tier-1 line drops into tier −1, then −2, then (bond only) −3, each refusal one tier at the same relative position; a line already in its bottom tier drops to its floor, `−0.62` for bond and `−0.35` for chemistry.
- **Cold turns count at zero.** A negative judge grade on an axis at `0` used to be lost to the clamp. It now takes the axis below zero, down to its line's floor.
- **Tier −1 is a buffer.** It has no name of its own and is spoken of as tier 1, so the first step below zero changes nothing she says.
- **Three labels.** Bond tier −2 is `dislike` (讨厌) and −3 `hatred` (恨); chemistry tier −2 is `resentment` (怨).
- **Her prompt names it.** Seventeen new composed names cover the cells with a line at tier −2 or below, and without a status the line reads `你和用户目前的关系是{名}` for those cells. The voice prompt gains one sentence for each new label.
- **Warmth and patience run lower.** Over a line below zero, the judge's levels 2 and 3 give less: down to `0.154` / `0.308` for warmth at chemistry's floor and `0.085` / `0.169` for patience at bond's. Level 1 reads `0`.
- **Dates cross zero too.** A date's one-tier cap now lets a tier-1 line fall into tier −1, and a line in its bottom tier to its floor.
- **What stays the same.** Every gate of the form *tier N or more* (her asks, the tones, dates, the wear ladders) reads a line below zero as tier 1. The relationship status is not moved by the negative tiers. Time does not move an axis below zero. Her silence reads `intrigue` and `tension` no lower than `0`. A chemistry move from tier 1 to tier −1 ends no intimate event; a fall into tier −2 does.

## Deployments

### Migration `0097` and deploy order

`0097` drops the generated `bond` and `chemistry` columns of `engine.companion_affinity` and adds them back with the line floors:

```sql
bond      GENERATED ALWAYS AS (LEAST(1, GREATEST(-0.62, (trust    + intrigue) / 2))) STORED
chemistry GENERATED ALWAYS AS (LEAST(1, GREATEST(-0.35, (intimacy + tension)  / 2))) STORED
```

Adding a stored generated column rewrites the table while the migration holds its lock. The stored `bond_tier` and `chem_tier` columns are unchanged: they are `smallint` with no check, and the new image writes the signed tier into them.

The migration sets `lock_timeout = '3s'`. If it cannot take its lock within 3 seconds, for example behind a long transaction on `companion_affinity`, it fails with nothing changed; run it again.

1. **Run `migrate` before the new image serves.** Dropping and adding back the columns breaks the cached statements of every image already connected, the new one included (step 2). And against a database without `0097`, SQL readers of `bond` and `chemistry`, the story director among them, read a line below zero as `0`.
2. **Replace every machine running the previous image right away.** The previous image reads `companion_affinity` with `SELECT *` through cached prepared statements. Once the columns are dropped and added back, each pooled connection's cached statement fails (`cached plan must not change result type`) until that connection is recycled or the process restarts. Until the swap, the previous image's affinity reads and writes fail. Keep the window between the two steps as short as you can.

### What the upgrade does to existing data

- **No backfill.** No axis is below zero before the upgrade, so every row reads as it did: the same scores, the same tiers, the same labels.
- A line goes below zero only from a refused action, a negative grade or a date settled after deploy.

### Rollback

The previous image runs against `0097` without errors once its connections are fresh, and the migration does not need reverting. It reads every line below zero as tier 1: it computes tiers from the axes with its own floor of `0` and never reads the stored `bond_tier` / `chem_tier`. Its time decay reads `intrigue` and `tension` below zero as `0`, and the next judged turn it writes on a row clamps all four axes to `0`, so the negative standing of that row is lost; until then, its snapshot can still show a negative `trust` or `intimacy`. History rows written by the new image keep their signed tiers in `state_after` and their new label keys in `label_changes`, and the previous image serves them as stored.

## Clients

1. **Signed tiers.** `bond_tier` is one of −3, −2, −1, 1..=5 and `chem_tier` one of −2, −1, 1..=5, never 0, on every `AffinitySnapshot` and in `state_after`. The OpenAPI schema no longer declares `minimum: 0` for them. A client that stores them unsigned must widen the type.
2. **Negative scores.** `bond` runs `−0.62..=1` and `chemistry` `−0.35..=1`; `trust` and `intrigue` go as low as `−0.62`, `intimacy` and `tension` as low as `−0.35`. `warmth` and `patience` stay `0..=1`. A bar that maps a score to a width needs a new lower end.
3. **Three label keys.** `bond_label` can be `hatred` or `dislike`, and `chemistry_label` `resentment`; `label_changes` uses the same keys. Tier −1 reports `acquaintance` and `spark`.
4. **Seventeen composed keys.** `composed_relation` can be `estranged_couple`, `arch_enemies`, `dangerous_rivals`, `love_hexed_enemies`, `tormented_lovers`, `life_and_death_foes`, `rift_marred_pair`, `incompatible_company`, `bantering_mock_foes`, `fated_nemeses`, `bickering_sweethearts`, `lifelong_exasperating_loves`, `one_meeting_grudge`, `piqued_friends`, `resentful_close_friends`, `brooding_confidants` or `aching_kindred_souls`. Their Chinese names are in [the composed relation](../affinity-model.md#the-composed-relation). It is `null` when both lines are at tier 1 or −1.
5. **`label_changes` is silent on 1 ↔ −1.** The two tiers share a label, so a move between them leaves `label_changes` `null`. The signed tiers in `state_after` show it.

## Crate users

In `eros-engine-core`:
- `BondLabel` gains `Hatred` and `Dislike`, and `ChemistryLabel` gains `Resentment`; an exhaustive `match` needs the new arms.
- `BondLabel::from_tier` and `ChemistryLabel::from_tier` take a signed `i8` tier, and `rank()` returns `i8` (`hatred` −2, `dislike` and `resentment` −1, `acquaintance` and `spark` 0). `from_score` reads the signed tier.
- `relationship::composed_relation` takes `(bond_tier: i8, chem_tier: i8)`.
- `tier_drop_target` takes the line: `tier_drop_target(line: AffinityLine, score: f64)`.
- New: `signed_tier(score) -> i8`, `Affinity::bond_tier_signed()` and `chem_tier_signed()`, `AffinityLine::floor()` and `bottom_tier()`, and the constants `BOND_FLOOR` (`−0.62`) and `CHEM_FLOOR` (`−0.35`).
- Unchanged in shape: `tier_index`, `Affinity::bond_tier()` and `chem_tier()` still return `u8` 1..=5, a line below zero reading as 1.
