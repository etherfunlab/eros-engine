# Eight more `ask_wear` styles — Design

- **Date:** 2026-12-04
- **Status:** Approved
- **Type:** Engine change. No migration, no route, no config key. Eight new
  values of the `ask_wear` action's `style`.
- **Owner:** enriquephl (sole dev)
- **Builds on:** `2026-12-01-ask-wear-design.md`. Everything there stands; a
  new style is one more row of its §4 table.

## 1. Intent

More outfits to ask her into, by name, without typing a `custom` one.

## 2. The styles

| `style` | Words | Group |
|---|---|---|
| `pajamas` | 睡衣 | general |
| `sexy_pajamas` | 性感睡衣 | passion |
| `hanfu` | 汉服 | general |
| `court_dress` | 西式宫廷服 | general |
| `yuppie` | 雅痞装 | general |
| `gentleman` | 绅士服 | general |
| `jk_uniform` | 日式校服（JK 制服） | general |
| `jersey` | 球衣 | general |

`WearStyle` goes from 21 styles and `custom` to 29 and `custom`; the new ones
sit after `topless`, `custom` last.

`sexy_pajamas` follows every rule `lingerie` has, because the rules read the
group and not the style: refused before the judge for a pair that is not
romance-compatible, with no bypass; the passion gate; the `emotional` reply;
a refusal lowers chemistry; not a fixed moment of the `erotic` tone. No new
style is kept into the water, and none has words of the engine's own: the
wardrobe steward dresses her from the words, and without it the words stand.

## 3. Approaches

- **A — rows in the existing table (chosen).** The rules already read the
  group.
- **B — leave them to `custom`.** A client could send the name, but
  `sexy_pajamas` would then be a general-group ask with no gate.

## 4. Non-goals

- No change to an existing style, to `custom`, or to what a group does.
- No per-style rule beyond the group.

## 5. Calls made by the builder of this design

Open to correction: the wire names; the words 西式宫廷服, 雅痞装 and
日式校服（JK 制服）.

## 6. Downstream

A client that lists the styles adds the eight; one that labels mature
content labels `sexy_pajamas` as it labels `lingerie`.
