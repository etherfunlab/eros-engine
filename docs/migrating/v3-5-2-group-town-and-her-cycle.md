# Migrating to v3.5.2: groups, the town and her cycle

**Applies to:**
- every deployment: migrations `0115` and `0116` must run before the new image starts;
- deployments that run [World Town](../world-system.md#world-town) with a `filter_prompt` of their own on `[tasks.world_reply]`: the speaker is not always the post's author;
- clients of the [events route](../api-reference.md#post-v2compsessionsession_idevents): a message it returns can be an ask of hers ([below](#4-her-cycle));
- clients that validate groups, history rows, town posts or town comments against a closed schema: new keys;
- code that embeds the crates: three functions, several structs and one enum changed.

A client that does not call the events route, sends none of the new fields and ignores unknown keys has nothing to change.

**Coming from before v3.5?** v3.5's migrations, `0113` and `0114`, still have to run before the new image starts: see [event scripts](v3-5-event-scriptwriter.md) and [card phases](v3-5-card-2-0-phases.md).

**Design:** [groups, town pictures and town mentions](../superpowers/specs/2027-01-01-group-join-turn-group-admins-town-pictures-and-town-mentions-design.md), [the `foam` style](../superpowers/specs/2027-01-01-ask-wear-foam-design.md), [her cycle](../superpowers/specs/2027-01-01-her-cycle-period-asks-and-ovulation-day-design.md)

## 1. Run the migrations first

| Migration | Adds |
|---|---|
| `0115` | `engine.chat_session_members.is_admin`, `false` for every member |
| `0116` | `with_image` (`false`) and `image_request` on `engine.world_posts`; `mention_instance_id`, with an index, on `engine.world_post_comments`; `world_post` among the allowed values of `engine.chat_images_events.source` |

Both are needed whether or not you use the features: the new image reads the first whenever it loads a group's members, and reads and writes the others in the town.

The previous image can keep serving on the migrated schema: every column is nullable or has a default. Its `migrate` cannot run any more, because an image refuses a database that carries a migration it does not know.

Let clients send the new fields once every process that serves chat runs v3.5.2. An earlier one ignores `joined` and `mention`, answers a blank `content` with `422`, and refuses the `foam` style with `422`. An earlier process that runs the town's sweeper answers a mention as the post's author.

## 2. If you have your own prompts

- **`[tasks.world_reply]`.** A character the user mentions now answers in place of the post's author, on the same prompt. The engine's first sentence names who speaks, so a prompt that says "you are the author of the post" contradicts it. Say that she is a character in the comments under a post, and leave who she is to the engine. The one in [`examples/model_config.d/world.toml`](../../examples/model_config.d/world.toml) shows it.
- **The image composer.** Only when you turn [town pictures](#town-pictures) on: their payload ends with a section `[贴文]`, the post the picture goes with. The built-in prompt knows it. A prompt of your own needs [the same sentence](../model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns), each variant of it included.
- **The prompt that writes the posts**, `[tasks.world_post]` or `[tasks.world_director]`. Also only with town pictures on: if it lists the output keys, list `image` too. This matters most where the JSON schema does not reach the model (`structured_output = false`, or a provider that only has a plain JSON mode): the prompt's list and the engine's one sentence are then all it goes by.

The header of `[character_state]` in her reply prompt is reworded: the card wins over it, and it wins over the world blocks above it. Nothing in the configuration reads it.

## 3. What a client can do

Each is off or unchanged for a client that does not use it.

### Groups

| To | Do |
|---|---|
| have the group react to members just added | send [`POST /v2/comp/group/{group_id}/message/stream`](../group-chat.md#a-join-turn) with `joined: [member_session_id]`. `content` may be blank then. An id that is not a member is `422` |
| draw a join notice | read `joined` on the user row in both history routes. Its `content` may be blank; an empty one is never a group's `last_message` |
| make a member an [admin](../group-chat.md#admins), or not | `PATCH /v2/comp/group/{group_id}/members/{member_session_id}` with `{"admin": true}` or `false`. It returns the group; `404 member_not_found` when the session is not a member |
| show who is one | read `admin` on each of the group's `members`, always present |

Admin is an identity the members know about. It gives no power in the engine.

### Town pictures

They are off until `[tasks.world_post_image]` is configured ([its keys](../model-config.md#tasksworld_post_image--a-town-posts-picture-opt-in)). It has a model chain of its own; `max_per_round`, 1 by default, caps the posts of one round that carry a picture.

| To | Do |
|---|---|
| know which posts want a picture | read `image` on each post of the feed. It does not say whether one was drawn: keep track of that yourself |
| get the prompt | [`POST /world/town/{user_id}/posts/{post_id}/image-request`](../api-reference.md#post-worldtownuser_idpostspost_idimage-request). Send a JSON body, `{}` at least; `image` in it is the chat send's block |
| draw | decode `composed_prompt` from base64 and use it verbatim, with the author's portrait as the reference |

The first call that succeeds fixes the prompt: later ones return the same and ignore their body, so send the style and the ratio you want on the first. `404`: the post is not visible or wants no picture. `409 image_unavailable`: the task is not configured, or the author's card cannot be loaded. `422`: a bad `image` block. `429`: the user's in-flight cap. With `"error": "upstream"` the composer failed and a later call tries again.

### Town mentions

| To | Do |
|---|---|
| address one character under a post | send `mention`, her instance id, with [the comment](../api-reference.md#post-worldtownuser_idpostspost_idcomments). She answers in place of the author. Offer only the post's author and the characters who have commented: anyone else, or one no longer active, is `422 mention_not_in_thread` and the comment is not stored |
| show `@name` in the text | write it into `content` yourself. The engine reads no name out of it |
| show whom a comment addresses | read `mention_instance_id` and `mention_name`, `null` when nobody |
| tell an answer from a comment of a round | read `source`: `"reply"` or `"round"`, `null` on the user's own |

All three keys are on every comment, in the feed and in the thread. A post can now get up to three answers in one pass, so `daily_cap` is used up faster where users mention several characters.

### One more style

`ask_wear` takes `style: "foam"`, a [naturism style](../life-events-needs.md#asking-her-to-change) that follows the rules of `leaf`.

## 4. Her cycle

For a character who has a [period](../life-events-needs.md#her-cycle). There is nothing to configure, and nothing is stored.

**What a client may have to handle.** On her period, or on her new [ovulation day](../life-events-needs.md#her-ovulation-day), a `sudden_desire` drawn by [the events route](../api-reference.md#post-v2compsessionsession_idevents) can be told as her asking the user for sex. The response is still a `sudden_desire` with a message, but `message.occasion` is `"life_choice"`, and the message's history row has the `life_choice` receipt of any ask. A client that draws every message of that route as a plain event should read `occasion` and draw this one as it draws her other asks. Left as it is, it shows her words without the choice to accept or decline, and the user can reply in text. While the ask waits, the events route draws nothing for that character, in any of her sessions: until the user answers it, sends an ordinary text message, or 24 hours pass. To have none of it, put `sudden_desire` in `kinds.disallow`.

**What an operator sees:**

- A `sex_together` with `protection: false` is no longer refused by her period. What the rolls leave open goes to the judge.
- One day in each 28-day cycle she accepts a `sex_together` more readily, `sudden_desire` is drawn more often, and after sex on it both false alarms are likelier until the cycle ends.
- In the decision audit, [`inputs.accept_chance`](../llm-audit.md#pde-judge-payload) is also recorded on those two kinds of turn, and can be above 1 on the first.
- When her ask fails to generate, its `sudden_desire` row stays, with no message.

## 5. Crate API

`eros-engine-core`:

- `WearStyle` gains `Foam`. An exhaustive match needs the arm, and `WearStyle::ALL` has 40 entries.
- `goodwill::action_roll` takes a `pde::CycleLift` between `fame` and `roll`. `CycleLift::None` keeps the behaviour it had; `pde::cycle_lift` derives the value.
- `events::DrawInput` has a new field, `sex_on_ovulation_day`.
- `pde::period_refuses` returns `false` for a `sex_together` without protection.

`eros-engine-store`:

- `WorldTownRepo::insert_user_comment` takes `mention: Option<Uuid>` and returns `CommentInsert` instead of `Option<FeedComment>`.
- `WorldTownRepo::list_reply_candidates` takes `thread_comments: i64` before `limit`.
- New fields: `GroupMember::is_admin`, `ChatMessageSlim::joined`, `PostInsert::with_image`, `FeedPost::image`, and `mention_instance_id`, `mention_name` and `source` on `FeedComment`.

`eros-engine-llm`: `TaskConfig` has a new public field, `max_per_round`.

## Rollback

Start the earlier image without its `migrate` step and leave the columns. Take `[tasks.world_post_image]` out first when its `filter_prompt` has variants (an array or a table): the earlier image refuses to boot on them. Otherwise it ignores the block. It knows no join line: its history returns such a row without `joined`, and one with no text as an empty message of the user's.
