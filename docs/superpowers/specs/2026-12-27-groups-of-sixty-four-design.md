# Groups of sixty-four

## Intent

A group holds up to 64 personas, 65 people with the user. It held seven. What cost
the same for every member stays bounded as the group grows.

## Owner's rulings

- The cap is 64 personas.
- With a working director there is no cap on how many speak.
- With no director, or one that gave nothing usable, the number of speakers is random,
  up to a quarter of the people present, the user counted, and so is who they are. This
  holds for small groups too.
- In a group of more than seven, the user's line is remembered by those who spoke or
  were mentioned.

## What changes

| | Up to 7 members | 8 to 64 |
|---|---|---|
| Rule fallback | the roll below | the roll below |
| Who remembers the user's line | every seated member | those who spoke or were mentioned |
| Who may roll for a reaction | every seated member | 7 members, drawn at random each turn |

**The fallback's roll.** The number is uniform from 1 to `floor((members + 1) / 4)`,
and at least 1: one speaker up to six members, one or two at seven, 1 to 16 at 64.
Mentioned members speak first, in the order they were mentioned, all of them even when
there are more than the roll gave; the others are drawn at random and speak in the order
drawn. The action is still `reply_text`.

**Loading.** Eight members load at a time, in place of one after another. The cast keeps
the join order for the handles `m1` to `m64`.

**Time.** The turn's one budget (`CHAT_QUEUE_GEN_TIMEOUT_SECS`) covers the director and
every speaker. When four fifths of it are used and somebody has spoken, no further speaker
starts: each one left gets a `speaker_error` with the code `generation_timeout`, and the
turn ends with `final` and runs its post-process. While nobody has spoken the next speaker
still starts. A speaker who overruns the whole budget ends the turn as before.

**The example prompt** says that in a large group three to six people usually answer.

There is no migration and no configuration key. The cap is a constant and the add path's
count.

## What stays

- The history window is 20 rows for the director and for each speaker; a speaker also
  reads every line of the turn so far.
- Each speaker's `[群聊]` block names all the others.
- Every member that left a mark on the turn is still judged by nobody: a group turn moves
  no affinity.

## Tests

- The roll at 1, 2, 3, 6, 7, 11 and 64 members; the mentioned seats; the order.
- Who remembers, at seven and at eight members.
- At most seven reaction calls among nine members.
- A turn out of time ends with `final`, the rest of the cast in `speaker_error`.
- A group of 64 is created, a 65th member refused.
