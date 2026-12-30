# Migrating to v3.5.1: World Town posts in a call of their own

**Applies to:** deployments that run the [World system](../world-system.md). There is no migration, and nothing has to change: without the new task, posts are written where they were.

**Coming from before v3.5?** v3.5's migrations, `0113` and `0114`, still have to run before the new image starts: see [event scripts](v3-5-event-scriptwriter.md) and [card phases](v3-5-card-2-0-phases.md).

**The other note for this release:** [the `jianghu` world and the `loyal` card key](v3-5-1-jianghu-and-loyal.md)

**Design:** [World Town posts from a call of their own](../superpowers/specs/2026-12-31-world-post-task-design.md)

## What is new to use

**`[tasks.world_post]`** writes the town's posts apart from the director, from what each character lived through that round. It adds one call per town-enabled owner per director round, a second only when the first times out or does not parse.

| Key | Default | |
|---|---|---|
| `filter_prompt` | none | Required: how the posts should read. A blank one refuses to boot, unless `WORLD_TOWN_DISABLED` is set |
| `model` or `model_preset`, `fallback`, `temperature`, `max_tokens`, sampling keys | as on any task | |
| `timeout_secs` | `300` | For each of the two calls |
| `structured_output` | `true` | |

The output is `{"posts": [{"instance_id", "content", "publish_at"}]}`. What the prompt can rely on is listed in [Posts](../world-system.md#posts), and [`examples/model_config.d/world.toml`](../../examples/model_config.d/world.toml) has a working section. When you add it, take the posts out of the prompt of `[tasks.world_director]`: that call is no longer asked for them.

**`user_language`**, an optional field on a one-to-one send, streamed or async, and on a group send: the language the user reads, as a BCP 47 tag such as `ja` or `zh-Hant`. The town's posts and comments are written in it. Send it on every message, as you do `user_timezone`. Without it the engine detects the language of the user's newest messages. For Chinese send `zh-Hans` or `zh-Hant`, not a bare `zh`. See the [API reference](../api-reference.md#post-compchatsession_idmessagestream).

## What changes without touching anything

- **The director reads the time.** Its payload has `current_time`, on the clock of the user's newest `user_timezone`, else UTC. When it writes the posts it also has `until`, the end of the interval, and `user_language`.
- **Posts no longer come out all at once.** A `publish_at` with the wrong date used to become the current moment. It now keeps its time of day and moves into the coming interval; one with no place there, that cannot be read, or that is another post's already is spread over the interval.
- **The town follows the user's language** in posts, comments and the author's replies, whatever language the characters' cards are in.
- **An empty shell is no round.** A director's reply that says nothing of any character, or a story director's whose `insight` sets no field, goes to the next fallback model, and fails the round when that one does the same. An empty `seed` in an otherwise good round leaves the previous seed. Before, such a reply was stored: the next round started the world over, or the character's `insight` was emptied.
- **A group send records** `user_timezone`, `user_country`, `user_region` and `user_language` on the user's message, as a one-to-one send does.

## Rolling out

An older version can share the database. It ignores `user_language` and writes posts as it did. Whichever process runs the world sweeper decides which version writes the posts, so put `[tasks.world_post]` into the configuration of a process that runs v3.5.1 or later.
