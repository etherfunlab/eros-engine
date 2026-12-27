# A flag for a picture that was ruled on and not asked for

A client decides for itself whether a picture gets drawn; the engine knows nothing of its
quotas or prices. Today a request without an `image` block also keeps the judge from ruling
on a picture at all, so a client that cannot draw this turn never learns that there would
have been one, and has nothing to show its user.

After this change the block no longer decides whether a picture can be ruled on. It decides
whether one that was ruled on is delivered.

| The client | Does |
|---|---|
| wants the prompt, drawn now or kept | sends `image`, as before; nothing changes |
| wants no prompt, but wants to know | sends no `image`, reads `image_withheld` |
| wants neither | sends no `image`, ignores the flag |

## 1. Whether a picture is possible

Only `[tasks.chat_image_prompt_compose]` decides. With the task configured, the judge's
context reads `本轮可发图=是` and an ordinary turn is asked about a picture, whether or not
the request has `image`. The group director is told the same.

This has a cost: every ordinary 1:1 turn without `image` now calls the judge and waits for
it. An operator who wants neither pictures nor the flag leaves the composer task out.

## 2. A withheld picture

The turn is ruled `reply_image` or `reply_text_image`, or she accepts an action that shows
her picture (`photo`, `strip`, `ask_wear`, …), and the request has no `image` block. Then:

- the turn becomes a plain `reply_text`: no composer, no wardrobe steward, no
  `image_request`, and the reply is not told that a picture follows;
- each `meta` frame of the reply carries `image_withheld: true`;
- each row of the reply is inserted with `metadata.image_withheld = true`, and both history
  routes return `image_withheld: true` on it, so an async turn, a replay and a reload have it
  too. (A reply is one row, unless a model broke off and another took over.)

The key is absent everywhere else, and never sits beside `image`. A turn that would not have
had a picture anyway (a ghost, a refusal, a date invitation) carries none. `image.force`
lives in the block, so a forced picture is never withheld.

## 3. Groups

The director's cue is settled the same way: the `cast` frame says `reply`, no second person
is seated, and that speaker's `meta` and row carry the flag.

## 4. What the judge counts

`[近期图片]` counts a withheld picture as one sent, and `上一条 AI 消息是图片` reads it as a
picture. The judge spaces pictures by that line; without this it would believe none was sent
and rule for one turn after turn. The transcript itself does not mention a withheld picture.

## 5. Not touched

Life events and life choices: the kind decides their picture, no judge does, and their own
`image` parameter keeps its meaning. The voice, image-edit and standalone compose routes.
No migration.

## 6. Approaches considered

- **The block decides delivery, not the ruling (chosen).** One rule, no new parameter.
- **A request switch for asking anyway.** Saves the judge call for a client that ignores the
  flag, at the price of a parameter and a second meaning of "no picture".
- **No change: always send `image` and do not draw.** Works, and stays available, but pays
  for a prompt that a client may not want.
