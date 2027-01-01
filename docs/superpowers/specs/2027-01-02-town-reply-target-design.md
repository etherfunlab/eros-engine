# Town comments: a character's reply names what it answers

Status: approved 2027-01-02. Target release: v3.5.3.

## 1. Intent

A user's town comment can mention a character. A character's comment says
nothing about whom it speaks to, so a thread of several characters and the user
reads as loose lines. A character's comment now carries the comment it answers.

Goals: every `world_reply` comment carries its target; a comment-round comment
carries one when the model names it; the post's author can answer another
character under her own post; a client can show "A replied to B" and can quote
or jump to the line.

Non-goals: answering a comment written in the same round; a character's comment
starting a round or a reply pass; a reply target on a user's comment (the user
has `mention`); nested threads.

## 2. Approaches

- **A. Point at the comment (picked).** One column; who is answered is derived
  from that comment's author, so the user and a character are both expressible.
- **B. Point at the character**, as `mention` does. The user has no instance id
  and would need a flag of their own, and the line answered is unknown.
- **C. `world_reply` only.** No prompt changes, but characters still talk past
  each other.

## 3. Storage

Migration 0117: `engine.world_post_comments.reply_to_comment_id uuid`, nullable,
`REFERENCES engine.world_post_comments(id) ON DELETE SET NULL`, a partial index
on the non-null values, and a CHECK that it is NULL on a user's comment. A
comment whose target is deleted becomes a plain comment. Existing rows stay NULL.

## 4. DTO

`FeedCommentDto`, in the feed, the thread route and the answer to a posted
comment, gains one key, always present:

```
"reply_to": null | { "comment_id": uuid, "instance_id": uuid | null, "name": string | null }
```

`instance_id` and `name` are the answered comment's author; both are `null` when
that is the user. The answered comment may be outside the page being read.

## 5. The reply (`world_reply`)

The engine sets the target: the newest unanswered user comment that is the
responder's, the one the header asks her to answer and `shared_memories` is
recalled by. The model is not asked.

## 6. The comment round (`world_comment`)

- Each comment in the payload carries `no`, a number from 1 that runs across all
  the posts of the payload.
- An output comment may carry `reply_to`, a `no`. It is a target when it is a
  comment under the same `post_id` and not one the character wrote herself.
  Anything else, a value of another type included, is no target, and the comment
  is kept as a plain one.
- **The post's author** may comment under her own post only with a target that
  another character wrote. Without one her comment is dropped, as today. She
  does not answer the user here; `world_reply` does, so that one comment is not
  answered twice.
- Rules 1 and 2 of the fixed rules say this; the other rules keep their wording.
- The insert checks the same conditions in its statement.

## 7. What counts as answered

A comment whose target is a character's comment answers nothing of the user's.
Otherwise the v3.5.2 rule stands: a comment that mentions a character is answered
by a later comment of hers; one that mentions nobody, by a later comment of the
author or by anybody's `round` comment. A row with no target counts as before.

The candidate scan and the pass read the same rule.

## 8. Who speaks to whom, in the prompts

In both town payloads a character's comment with a target carries `to`: the name
of the answered character, or `user`. A user's comment keeps `to` for its mention.

Since a character's comment can now be `to` the responder, the header for a
mentioned character names the user's comments only:

`你是「{name}」。用户在「{author}」的贴文下 @ 了你（author 为 user、to 为你的留言），请自然回应用户最近一条 @ 你的留言。`

The author's two headers are unchanged: both already speak of the user's comments.

## 9. Cost

The triggers of both calls, the cooldown and the daily cap are unchanged.
`world_reply` runs somewhat more often, for the comments §7 no longer counts as
answered, inside the same cap.

## 10. Docs

`world-system`, `api-reference`, `model-config` where they describe the town
(English and Chinese), in a docs PR after the code. No migrating guide: the
change is additive.

## 11. Left to the builder

Exact wording of rules 1 and 2, the SQL's shape, and the tests.
