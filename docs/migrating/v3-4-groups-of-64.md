# Migrating to v3.4: groups of up to 64

**Applies to:**
- deployments that use group chat, above all those without `[tasks.group_director]`;
- clients that draw a group's cast or its size limit;
- anything that calls `eros_engine_core::group::fallback_cues`.

The other notes for this release: [several messages answered by one reply](v3-4-async-burst-merge.md), [internet cafes and card 1.7.6](v3-4-internet-cafe-and-card-1-7-6.md), [the time of day in pictures](v3-4-picture-time-of-day.md), [the withheld picture](v3-4-withheld-picture.md), [the old judge contract removed](v3-4-legacy-judge-removed.md), [the migration baseline](v3-4-migration-baseline.md).

**Design:** [`2026-12-27-groups-of-sixty-four-design.md`](../superpowers/specs/2026-12-27-groups-of-sixty-four-design.md)

There is no migration, no configuration key and no switch.

## What changes in the groups you already have

- **The rule fallback seats fewer speakers.** With no director, or one that gave nothing usable, every member used to answer. Now the mentioned members answer, and random others until the turn has its number of speakers: 1 in a group of up to six, 1 or 2 at seven ([the rule fallback](../group-chat.md#the-director)). A deployment that relied on everyone answering should configure `[tasks.group_director]`, or send every member in `mentions`.
- **A long cast ends in `final`.** Once four fifths of `CHAT_QUEUE_GEN_TIMEOUT_SECS` are used and somebody has spoken, no further speaker starts. Each one left gets a `speaker_error` with the code `generation_timeout`, and the turn ends as an answered one ([failure and settle](../group-chat.md#failure-and-settle)). A client that already handles `speaker_error` has nothing to change.

## What is new above seven members

| | Up to 7 members | 8 to 64 |
|---|---|---|
| Who remembers the user's line in 1:1 | every seated member | those who spoke or were mentioned |
| Who may react to the user's message | every seated member | seven, drawn at random each turn |

An eighth member used to be refused with `409 group_full`; now the 65th is. A client that wants a lower limit enforces its own.

A working director has no limit on how many it seats, and speakers answer one after another, so a prompt written for small groups may cast long turns. The example prompt gained one sentence for this, 「人多的群通常三到六个人接话。」; add it to your own `filter_prompt` if you open larger groups.

## The crates

- `group::fallback_cues` takes the seats in the order they would speak, how many of them were mentioned, and a uniform draw in [0, 1).
- `group::SMALL_GROUP` is new: the seven of the table above.

## Rollback

Run the previous image. A group that already has more than seven members keeps them and still works there, with every member loaded one after another, remembering every line and rolling for reactions; adding one more is refused.
