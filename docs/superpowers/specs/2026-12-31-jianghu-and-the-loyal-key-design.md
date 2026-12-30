# The `jianghu` premise and the `loyal` card key

Status: approved 2026-12-31. Ships in v3.5.1. The card version stays 2.0.

## 1. Why

A card can live in `crime_city`, where people take risks and steal. The jianghu is the same sort of world with another creed: its people stand by their friends. A world's name does not reach her reply prompt; what makes a persona of `crime_city` talk like one is the card key it gives a default, `loves_stealing`. No key says that she stands by her friends, so the premise alone would change nothing in a chat.

## 2. Approaches

| | What it does | Trade-off |
|---|---|---|
| **A premise and a card key (chosen)** | `jianghu` reads an absent `loyal` as `true` | One more key; any card in any world can use it, and a card can turn it off |
| A sentence bound to the world | as the nature class has one | A card cannot turn it off, no other world can use it |
| The world's name only | the scene line | Nothing changes in a chat |

## 3. `jianghu`

- A premise of the `modern` class: alone it reads `modern`'s list and `fighting_together`; among several worlds it brings `fighting_together` over any place, as `uncanny_powers` and `crime_city` do, unless a world without weapons (`atlantis`) is among them.
- `["ancient", "jianghu"]` is the age of swordsmen, `["modern", "jianghu"]` the gangs of today.
- World line: 江湖，人人讲义气
- It reads an absent `loyal` as `true`. It reads no other key its own way: neither `risky` nor `loves_stealing`.
- 84 worlds, 57 places and 27 premises.

## 4. `loyal`

- `art_metadata.loyal`, a boolean, read as `loves_stealing` is: what the card writes; absent or no boolean, `true` in `jianghu` and `false` elsewhere.
- `true` adds 你很讲义气。 to her trait sentences, after `sentimental`'s and before the nature sentence. `false` adds nothing.
- `true` reads the user's `fight_together` as `love` when her `fighting` is neutral, in place of `risky`: accepted two times in three before the judge. `fighting` set to `love` or `dislike` still decides. `spar_together`, a bout between the two of them, does not read it.
- A `fight_together` her world has no fight for is refused first, as before.

## 5. The card version

`spec_version` stays `"2.0"`: `loyal` and `jianghu` join the 2.0 document. The importer passes `art_metadata` through whole, so what it accepts does not change. No migration and no configuration key.

## 6. Not in this change

No life event, item or together action of its own, and no weight. Voice reads trait sentences no more than it did.
