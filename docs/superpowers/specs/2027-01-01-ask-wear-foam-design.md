# `ask_wear`: the `foam` style

A small addition for v3.5.2.

## Intent

`ask_wear` gains one style in the naturism group: `foam`, her body covered by
foam and nothing else. It is `leaf` with foam in place of the leaves.

## What it is

`style: "foam"`, group naturism (`ActionGroup::Nude`).

| Read by | Words |
|---|---|
| the style's name | `泡沫` |
| the action line | `想让你只用泡沫遮住身体` |
| the judge's two answers | accept: `只用泡沫遮着`; refuse: `不换` |
| her clothing in the picture and the reply, once accepted | `身上只用泡沫遮着` |

Everything else is what `leaf` does:

- Her `naturism` taste is rolled before the judge, as for every naturism
  style; a refusal drops chemistry.
- The engine writes her clothing line itself, for any pair, and does not ask
  the wardrobe steward.
- `fkk` on the ask is ignored: there is nothing to undo.
- Her worlds: `unclothed` refuses every `ask_wear`; `no_outerwear` and
  `leaf_clothes` do not keep `foam` among the styles they leave, so the ask is
  refused before the judge and drops nothing; `no_underwear` leaves it.
- It is not carried into a wet event: those dress her by their own rules.

## Approaches

(a) A style beside `leaf`, sharing every rule of its group. (b) A `custom`
outfit named by the client. Chosen: (a). A `custom` ask goes to the wardrobe
steward and is not a naturism style, so it would read and be judged
differently.

## Not changed

The OpenAPI document: `style` is a string there. No migration.

## Docs

`life-events-needs` and `api-reference` (English and Chinese), in the docs PR.
