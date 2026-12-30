# Migrating to v3.5.1: the `jianghu` world and the `loyal` card key

**Applies to:** clients that write character cards. There is no migration and no configuration key, and nothing has to change: a card that writes neither reads as it did. `spec_version` stays `"2.0"`.

**The other note for this release:** [World Town posts in a call of their own](v3-5-1-world-town-posts.md)

**Design:** [the `jianghu` premise and the `loyal` card key](../superpowers/specs/2026-12-31-jianghu-and-the-loyal-key-design.md)

## What is new to write

**`setting: "jianghu"`**, a premise: the jianghu, where everyone stands by their friends. Lay it over a place: `["ancient", "jianghu"]` for swordsmen, `["modern", "jianghu"]` for the gangs of today. Alone it reads `modern`'s list, phones and cars included. It gives `fighting_together` over any place, so the user's `fight_together` is not refused for her world, unless `atlantis` is among them. It reads an absent `loyal` as `true`.

**`loyal`**, a boolean, in any world. `true` adds 你很讲义气。 to her reply prompt, and she takes the user's `fight_together` two times in three before the judge is asked, whatever `risky` says. `fighting` set to `love` or `dislike` still decides, and `spar_together` does not read the key. `false` turns it off in `jianghu`.

`setting` has eighty-four values, twenty-seven of them premises. The full list is in [the character card](../eros-character/eros-character-v2.0.md#the-worlds).

## Rolling out

An engine older than v3.5.1 ignores `loyal` and drops `jianghu` as an unknown word: `["ancient", "jianghu"]` reads as `ancient` there, and `jianghu` alone as `modern`. Offer the two in a client once every process that serves chat runs v3.5.1.
