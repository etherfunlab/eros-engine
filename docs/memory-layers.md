# Memory layers

[English](memory-layers.md) · [中文](memory-layers.zh.md)

Memory is kept in two layers. The **shared layer** is read by every persona of
a user: their tastes and routine, how they feel about love, what they asked
not to have done to them. In the [world system](world-system.md) the world
director reads it too. The **private layer** belongs to one relationship and is
read by that persona alone: what the user told it about their situation and
health, their own words to it, and the relationship's story as the engine
writes it up from the conversation — a running arc, dated episodes, and a
journal of moments that come back on their anniversaries. It is private as
memory: what it holds can still reach another persona
[through the world system](#who-else-reads-the-shared-layer).

One question decides the layer of a memory: if the user talked to another
persona, would they want her to know this?

This page covers how both layers are written, stored, recalled and put into
the prompt. The model before v2.6.0 is documented as
[memory (legacy)](memory-layers_legacy.md); the
[v2.6.0 migration guide](migrating/v2-6-0-memory.md) covers the upgrade.

## How it fits together

Five writers, each on its own schedule:

| Writer | When it runs | What it writes |
|--------|--------------|----------------|
| [Raw-turn writer](#the-raw-turn-writer) | Every substantive turn outside a date, in post-processing | The user's line, embedded, into the private layer of `companion_memories` |
| [Dreaming](#dreaming) (`[tasks.dreaming_scan]`) | Per relationship, at 20 pending turns or once the relationship has gone idle | Memories of both layers, one episode, journal moments |
| [Arc rewrite](#the-arc) (`[tasks.arc_rewrite]`) | Every fourth episode | The relationship's arc |
| [The engine itself](#the-journal) | At the turn the moment happens, no LLM call | Journal rows for the first meeting, tiers reached, gifts and the first kiss |
| [A date's settlement](activities.md#memory) (`[tasks.activity_judge]`) | Once per date, when it is settled | One episode, a `date` journal row, journal moments |

And what reaches a 1:1 prompt:

| Prompt part | Comes from |
|-------------|------------|
| `[user_profile]`, first group | The user's [views](insights.md#chat-prompt), how they regard people and things (not part of this page's tables) |
| `[user_profile]`, the other groups | Shared memories recalled by similarity and grouped by category |
| [`[relationship_memories]`](#relationship_memories) | What the user told this persona about their situation; the relationship's arc, latest episodes and nearest journal moments; its recalled raw lines |
| [`[limits]`](#limits) | Every limit the user stated, to any persona |
| Anniversary lines under `[now]` | The journal's recurring rows |

How much of it reaches the prompt is set by the request's `memory_scope` and,
within that, by the relationship's affinity ([Affinity gate](#affinity-gate)),
except for `[limits]`, which every scope carries, and parts a voice call froze
at its first turn ([Voice turns](#voice-turns)).

## Shared and private

| Layer | Keyed by | What it holds | Lifetime |
|-------|----------|---------------|----------|
| **Shared** | the user (`instance_id` NULL) | Memories the scan extracted that every persona of the user may read, and the [world director](#who-else-reads-the-shared-layer) | Until the owner deletes them or the user is erased; limits in a [voice call's copy](#voice-turns), until the erase |
| **Private** | the persona instance | What the user told this persona about their situation and health, their raw lines to it, and the relationship's arc, episodes and journal | Until the relationship is archived or the user is erased; the owner can delete the extracted memories. The situation lines and the arc in a [voice call's copy](#voice-turns) stay until the erase |

In both layers, the extracted memories and the raw lines also go when the
session they come from is deleted from the database. No route of the engine
deletes one; an archive only marks it.

The scan labels every memory with a domain, and the domain decides the layer:

| Domain | About | Layer | In the prompt |
|--------|-------|-------|---------------|
| `romance` | What the user feels and expects in love | Shared | Recalled by similarity |
| `everyday` | Hobbies, routine, food and drink, allergies and what they do not eat | Shared | Recalled by similarity |
| `limit` | What the user said not to do to them, and how they want to be addressed | Shared | Whole, every turn |
| `other` | What fits none of the others | Shared | Recalled by similarity |
| `circumstance` | Work, education, family, money, identity, and what is going on in their life | Private | Whole, on 1:1 turns |
| `health` | Body, mind and medication, except allergies and food | Private | Whole, on 1:1 turns |

The names and their layers are the engine's. What each one covers is told to
the model by the deployment's prompt; the descriptions follow the example
prompt. "Whole" means without a search, within a character budget. The scopes
and tones that leave them out are under
[Retrieval and injection](#retrieval-and-injection).

**Situation and health are private** because they were told to someone. A user
who tells one persona about a debt or a diagnosis has not told the others. The
memory is read by that persona only and enters no export.

**Limits are shared** because they hold whoever the user is talking to. Kept to
one persona, a limit would have to be stated again to each of the others.

If you tell Aria you're allergic to peanuts, that is `everyday`: Kenji can know
it too, once he and the user are past strangers. If you tell Aria you lost your
job and the scan labels it `circumstance`, Aria has it in mind when the two of
you talk 1:1 and Kenji does not read that memory, though the
[world system](#who-else-reads-the-shared-layer) can carry the news to him. If you tell Aria not to call you "baby",
that is `limit`: Kenji reads it from his first message on. If Aria mentioned she
is reading Bishop tonight, that belongs to the relationship: Kenji shouldn't
pretend to know. A memory exists once a [scan](#dreaming) has read the line it
comes from, so none of this is immediate.

A new memory that the scan labels as an opinion, a belief or a sexual
preference is not stored ([the dropped labels](#dreaming)); how the user regards
people and things is the subject of [views](insights.md). A row already stored
under such a label stays readable, and the raw lines hold whatever the user
typed.

### Who else reads the shared layer

For a user enrolled in the [world system](world-system.md#the-director-round),
each round of the world director reads the 15 newest shared memories, limits
included. No affinity gate and no `memory_scope` applies to that read. It takes
no private memory. Where the deployment lists its
[recalled domains](#recall), the read takes the listed ones and the limits only.

What the director writes in that round reaches the personas in three ways:

- `[world_memories]`, in 1:1 and group prompts;
- [what they are to each other](world-system.md#relations-between-personas),
  the last meeting included: `[acquaintances]` in a 1:1 prompt, the lines about
  the other members in a group;
- [World Town](world-system.md#world-town) posts, for a user with the town on,
  which the user's other personas read when they comment.

None of the three follows `memory_scope` or the [affinity gate](#affinity-gate).
A shared memory can therefore colour what a tier 1 persona says, or a turn under
`none`.

With [World Stories](world-system.md#feeding-world-memories) on, the director
also reads each persona's recent story events, and the story director writes
those from that persona's recent chat with the user, among other inputs. No
memory row of the private layer is read, but what the user told one persona,
situation and health included, can show in what another is told.

## Storage

**`companion_memories`** holds the rows of both layers, told apart by
`instance_id`:

```sql
CREATE TABLE engine.companion_memories (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    session_id   UUID NOT NULL REFERENCES engine.chat_sessions(id) ON DELETE CASCADE,
    user_id      UUID NOT NULL,
    instance_id  UUID,                         -- NULL = shared layer
    content      TEXT NOT NULL,
    embedding    VECTOR(512) NOT NULL,
    category     TEXT,                         -- fact|preference|event|emotion|relation on extracted rows; NULL on raw-turn rows
    metadata     JSONB,                        -- the scan's other fields, of which the engine reads `domain`; NULL on raw-turn rows
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

The shared layer holds extracted rows only. The private layer holds both kinds:
extracted rows, which are its situation and health memories, and raw-turn rows.

Three filtered indexes serve the reads by owner and by session:

```sql
CREATE INDEX idx_memories_user_profile
  ON engine.companion_memories(user_id)
  WHERE instance_id IS NULL;

CREATE INDEX idx_memories_session
  ON engine.companion_memories(session_id)
  WHERE instance_id IS NOT NULL;

CREATE INDEX companion_memories_extracted_owner_idx
  ON engine.companion_memories (user_id, created_at DESC, id DESC)
  WHERE category IS NOT NULL;
```

The third serves the situation memories, the limits and the owner's list, which
are read newest first.

**The relationship's story** lives in its own tables, keyed by the persona
instance. None of them carries a `user_id`; the instance determines the
owner.

| Table | One row per | What it holds |
|-------|-------------|---------------|
| `relationship_episodes` | scanned stretch of conversation, or settled date | A summary of at most 400 characters, with `started_at` / `ended_at` taken from the first and last row it covers, and whether the arc has folded it in yet. Append-only. |
| `relationship_arcs` | relationship | `opening` (how it began, at most 150 characters, written once), `arc` (the story so far, at most 900 characters) and `previous_arc`. |
| `relationship_journal` | moment | `occurred_on` (the user's local day), `kind`, `realm` (`real` or `roleplay`), a one-sentence `summary` of at most 200 characters, an optional `due_on`, and an embedding for semantic recall. |
| `relationship_scan_state` | relationship | The scan's bookkeeping: cursor, pending-turn count, claim, failure counts, the user's last known timezone. |
| `relationship_scan_events` | scan or arc attempt | Counts, ids, the model and status names, no text of the user's; for operators ([LLM audit](llm-audit.md#relationship-scanner)). Kept when the relationship is archived. |

## Embedding

`voyage-4-lite` through Voyage's native API by default: 512 dimensions,
multilingual. The schema is `VECTOR(512)`, and non-Voyage routes have
`dimensions: 512` forced on the wire.

`[tasks.embedding]` picks the route. A `@provider` suffix on `model` sends the
calls elsewhere: `@openrouter` uses the built-in OpenRouter embeddings
endpoint (URL overridable via `[providers].openrouter.embeddings`), and
`@<name>` uses any `[providers]` entry that declares an `embeddings` URL (key
read from `<NAME>_API_KEY`). Alternatively a `model_read`/`model_write` pair
splits the recall and storage models. The pair must appear together, is
mutually exclusive with `model`, and is restricted to Voyage models of the
voyage-4 series and above, the only lineup that guarantees one shared vector
space across model sizes.

```rust
// crates/eros-engine-llm/src/embedding.rs — EmbeddingRouter
pub async fn embed_query(&self, text: &str) -> Result<Vec<f32>, LlmError>;    // read backend
pub async fn embed_document(&self, text: &str) -> Result<Vec<f32>, LlmError>; // write backend
```

`embed_query` serves per-turn recall, `embed_document` every storage path. On
the Voyage backend the two become different `input_type` hints (`query` vs
`document`); the OpenRouter-compatible wire has no such hint, so there the
split only matters when `model_read` and `model_write` actually differ.

A missing key fails the boot. The `VOYAGE_API_KEY` check fires only when the
resolved route includes a Voyage backend; OpenRouter and custom routes are
checked on their own keys (`OPENROUTER_API_KEY` / `<NAME>_API_KEY`).

## The raw-turn writer

`write_turn` runs in post-processing on **every** substantive turn (a
non-empty user utterance and at least one non-empty assistant message) except
the turns of a [date](activities.md#memory), which reach memory once, when the
date is settled. It embeds **the user's utterance only** and writes one row,
into the private layer of the relationship, with `category = NULL` and
`metadata = NULL`. The row is prefixed `用户：`, so a recalled line reads as what
the user said. No raw line is written to the shared layer: only the persona a
line was said to can recall it. The assistant's prose is never embedded: fed
back into the prompt through recall, it pulled replies toward repeating a line.

**Group turns** embed the user's message once and write one row per
member into that member's private layer: every seated member of a group of up to
seven, whether or not it spoke, since every member was present, and in a larger
group only those who spoke or were mentioned. A member whose persona instance is inactive is not
seated that turn. Nothing goes to the shared layer. Group rows carry the group
as `session_id` and the prefix `（群聊）用户：`, so a later 1:1 recall knows where
the line was said. See [group-chat.md](group-chat.md#what-reaches-11).

**What is not embedded.** `engine.chat_messages` holds the full transcript as
plain text and is never embedded; it is the source of truth for what was said.
The [views](insights.md) reader writes its own tables and nothing here.

## Relationship memory

Dreaming reads one relationship's conversation, one persona instance and its
owner, and writes its story up as episodes, an arc and a journal; it also
writes the memories about the user it finds along the way, to the layer each
belongs to. Everything here is extracted from the conversation, and the user
never writes it. No endpoint exposes the episodes, the arc or the journal; the
extracted memories are in the [owner's list](#archive-and-erasure).

### Dreaming

Dreaming is the relationship scan, `pipeline::dreaming`. It keeps one cursor
per relationship and reads forward from it.

- **Counting.** Every 1:1 text turn adds one pending turn to its
  relationship, and so does a voice turn unless `DREAMING_VOICE_DISABLED` is
  set. Group turns do not count, nor do the turns of a
  [date](activities.md#memory). A relationship's first counted turn creates
  its scan state, with the cursor just before that turn; earlier history is
  read by the [backfill](#earlier-history).
- **At 20 pending turns** the text turn's post-processing scans inline, after
  the turn's other writes, up to the turn's own newest row. A voice turn never
  scans inline.
- **Idle flush.** The dreaming sweeper wakes every `DREAMING_TICK_SECS`
  (default 300) and scans up to 10 relationships with at least **3** pending
  turns whose last counted turn is older than `DREAMING_IDLE_SECS` (default
  3600), longest-waiting first. A relationship under 3 pending turns waits
  until it has 3; its rows are read by the scan that eventually reaches it.
- **One at a time.** Both paths claim the relationship before scanning, so two
  workers never scan it at once.
- **Off switches.** Without `[tasks.dreaming_scan]` nothing is scanned.
  `DREAMING_DISABLED=1` (or `DREAMING_TICK_SECS=0`) stops both the sweeper and
  the inline scan. Turns are still counted either way, and the engine's own
  journal rows are still written.

A scan reads at most **60** rows after the cursor: the user and assistant rows
of the pair's non-archived text and voice sessions, in time order, never
the product-QA rows of versions before v3.4 and never a date's sub-session. They go to the model as one transcript, a line per row
stamped `[#n YYYY-MM-DD HH:MM]` in the user's timezone (the last valid one a
text turn of the relationship carried; UTC without one). Voice assistant rows
lose their TTS audio tags first. A user row that carried an action shows its
marker and, once the persona answered, the outcome.

One `dreaming_scan` call returns all three products: memories about the user,
one episode summary and any journal moments. The reply contract is in
[Model config](model-config.md#tasksdreaming_scan--relationship-scan-opt-in).
The memories and journal summaries are embedded in one batch call; the
episode is written, then the memories, then the journal rows, and the cursor
moves to the last row read. Rows past the 60-row cap wait for the next scan. A
stretch with nothing readable moves the cursor without a call.

**Where a memory goes.** The engine files each memory by the `domain` label the
model gave it, with ASCII whitespace trimmed and case folded. The model is not
asked for a layer.

| Label | Filed as |
|-------|----------|
| `romance`, `everyday`, `limit`, `circumstance`, `health`, `other` | The same name |
| `career`, `education`, `finance`, `family`, `basic_profile`, `location_culture` | `circumstance` |
| `mental_health` | `health` |
| `lifestyle`, `hobby`, `communication`, `technology` | `everyday` |
| `sexuality`, `kink`, `politics`, `religion`, `ideology`, `friendship`, `personality` | Not written ([insights.md](insights.md)) |
| Anything else, or no label | `other` |

`circumstance` and `health` rows go to the private layer of the relationship
scanned; the rest go to the shared layer, under the instance's owner. The label
alone decides, so a situation the model labels `other`, or with a name the
engine does not know, is shared. The filed name is stored as `metadata.domain`;
the other keys of the memory are stored as written, except `basis`.

**What a memory rests on.** A scan prompt may ask each memory to name the rows of
the transcript it rests on, in an array `basis`; the example prompt does. A
memory whose `basis` is a non-empty array is written only when every element
names a row of the user's that the scan was shown, a button press shown as one
included. Row 3 is named by `"#3"`, `"3"` or the integer `3`. One element that
names a row of the persona's, names a row that is not there or is anything else
drops the memory. A memory with no `basis`, with an empty array or with
something other than an array is not checked, nor are the episode and the
journal. `basis` is never stored. The check does not stop a memory that cites the
user's row and misstates it.

**Repeats.** A `circumstance`, `health` or `limit` memory whose cosine
similarity to a stored row of the same layer and domain is 0.96 or more is not
written. These domains are read whole, so a repeat would take the room of
another row. Memories of the other domains are not compared.

The log line `dreaming scan: memories` counts, per scan, the memories written,
how many of them are private, the repeats skipped, the memories dropped for
their label and, as `uncited`, those dropped for their `basis`.

A failed call, an unparsable reply, a failed embedding call or a database
error before the writes leaves the cursor where it was, and the sweeper
retries after one idle period. The third consecutive failure skips the
stretch with a warning; its raw rows stay in `chat_messages`. An archive or
erasure that lands while a scan is running wins: the scan writes nothing
further.

### The arc

The arc is the relationship's story so far, rewritten from the episodes as
they accumulate. Every fourth episode triggers a rewrite
(`[tasks.arc_rewrite]`, an engine-owned prompt) from the opening, the previous
arc and the episodes not yet folded in, each with its dates. The prompt asks
for time order: an earlier state kept as 曾经……后来……, older events compressed
more, each act attributed to the side that did it, and roleplay written as
roleplay. The first rewrite also writes the **opening**, how the relationship
began, which is never rewritten.

**The length window.** The request ends with the length this rewrite must have:

```
【字数】这一版不少于 623 字、不超过 900 字，尽量写在 683 字以内。
```

- The upper bound is 900 characters.
- The lower bound is 70% of the previous arc, rounded up, and is stated only
  when that arc is longer than 300 characters. Without one the line reads
  `【字数】这一版不超过 900 字，尽量写在 600 字以内。`
- The target is 60 characters above the lower bound, never under 600 or over
  800.

**Refusals.** The engine refuses a rewrite outside that window and, on the first
rewrite, one that lacks an opening or has one over 150 characters. A refused
rewrite is asked for once more in the same run, with what was wrong and the
window again. A reply that does not parse and a call that fails are not asked
for again.

When the run ends without an accepted rewrite, the previous arc keeps serving
and the rewrite is tried again at the next fourth episode, with the waiting
episodes carried along; after three such runs in a row they are marked folded
without a new arc. Without `[tasks.arc_rewrite]` episodes stay unfolded, and
the first rewrite after the block is added folds all of them.

A run leaves one row in `relationship_scan_events`. Its `reject` holds the
reason of the first refusal (`too_long`, `shrunk`, `opening_missing` or
`opening_too_long`), also when the second reply was accepted. A run with a
refusal can bill two calls; the row's `generation_id` is that of the last, and
`NULL` when the last call brought no reply.

### The journal

The journal records the relationship's moments, one dated row each. Every row
has a `realm`: `real` for what happened between the persona and the user,
`roleplay` for a scene they played. The realm follows **initiative**, not
physical reality: `real` when the character initiates, or the user invites
and the character agrees; `roleplay` when the user supplies the script, sets
the scene or narrates the moment and the character performs it.

The engine writes some rows itself, with no LLM call and `realm = real`:

| Moment | `kind` | Comes back |
|--------|--------|------------|
| The relationship's first chat, journaled when its first turn is counted and dated by its earliest chat row | `first_meet` | monthly, then yearly |
| A bond label above `acquaintance` or a chemistry label above `spark`, reached for the first time, in the affinity write's transaction | `tier_reached` | no |
| An accepted `give`, `gift` or `tip` action (a tip never states its amount) | `gift` | no |
| The first accepted `kiss` or `french_kiss` action | `first_intimacy` | no |
| A [date](activities.md#memory), at its settlement, dated the user's local day it started: `约会：在{place}，{content}` | `date` | no |

A label already journaled for the relationship is not journaled again, even
when a later session reaches it anew. When a line falls, its `tier_reached`
rows for the labels it fell below are taken back while they are under 24
hours old, whether the drop came from a judged turn, a refused action or a
life choice. No other action is journaled.

The scan's model writes the rest: `confession`, `first_intimacy`, `conflict`,
`reconciliation`, `promise`, `gift`, `shared_plan` and
`user_shared_milestone`, each dated by a stamp of the transcript it came
from. A settled date's judge writes moments of the same kinds but `gift`, all
`real` and dated the day the date started. A `promise` or `shared_plan` with a
due date comes back on that day.
Where only one row makes sense, a key keeps the first writer: one
`first_meet`, one `first_intimacy` per realm, one `gift` per message, one
`tier_reached` per line and label.

The engine's own rows are written without a vector; the dreaming sweeper
embeds them at its next tick, up to 100 per tick in one call. Until then, and
on a deployment whose sweeper does not run, they stay out of semantic recall.
Anniversary lines do not need a vector.

### Earlier history

Live scanning starts at each relationship's first counted turn. The
`backfill-dreaming` subcommand reads the history before it
([Deploying → Subcommands](deploying.md#subcommands)): a manual, paid
operator step that `serve` never runs.

## Retrieval and injection

Memory is read back into the prompt on each turn, gated by the request's
`memory_scope` (values in [api-reference.md](api-reference.md); default
`neutral_and_relationship`). The reply handler (`pipeline::handlers`) builds
the context from these sources:

- **Views.** How the user regards people and things stands first in
  `[user_profile]`. `memory_scope` and the relationship's affinity decide which
  categories a turn may use ([insights.md](insights.md#chat-prompt)).
- **Shared layer.** Extracted memories recalled by similarity and grouped by
  `category`, after the views in `[user_profile]`, and the user's limits in
  [`[limits]`](#limits). The recalled memories need a scope that keeps the shared
  layer (`full` / `neutral_and_relationship`); the limits are read in every scope.
- **Private layer.** The user's raw lines to this persona, recalled by
  similarity to the current turn, plus, on 1:1 prompts, what the user told it
  about their situation and the relationship's arc, latest episodes, nearest
  journal moments and anniversary lines. All of it needs a scope that keeps the
  private layer (`full` / `neutral_and_relationship` / `relationship_only`); on a
  voice call, the scope of the first turn decides for the parts frozen there
  ([Voice turns](#voice-turns)).

A reply in the `emotional`, `erotic` or `drowsy` tone has no `[user_profile]`
section and recalls nothing by similarity. Of memory it carries the latest
episodes and `[limits]`.

`memory_scope = none` skips the injection of both layers, all but `[limits]`.
On a voice call the parts frozen at its first turn are an exception too: a later
turn under `none` still carries them, all but the views
([Voice turns](#voice-turns)).
**`memory_scope` gates the prompt, never memory writes:** under `none` the
raw-turn writer still stores the turn, the turn still counts toward dreaming,
and the views reader and the affinity evaluation still run. The scopes a turn
records also decide whether the pair can be asked a romantic life choice
([life-events-needs.md](life-events-needs.md#the-romantic-choices)).

### Recall

Each search ranks the owner's rows by pgvector's `<=>` cosine distance to the
turn's query. There is one per layer: the shared layer's extracted rows without
the `limit` ones, and the relationship's raw lines. The situation memories and
the limits are not searched; they are read whole. Every search filters by owner
first and sorts the result:

```sql
WITH owned AS MATERIALIZED (
  SELECT id, session_id, user_id, instance_id, content, category, metadata,
         created_at, embedding <=> $2::vector AS distance
  FROM engine.companion_memories
  WHERE user_id = $1 AND instance_id IS NULL AND category IS NOT NULL
    AND metadata ->> 'domain' IS DISTINCT FROM 'limit'
)
SELECT id, session_id, user_id, instance_id, content, category, metadata,
       created_at, 1 - distance AS similarity
FROM owned
ORDER BY distance
LIMIT $3;
```

The materialized CTE keeps the ranking exact. Ordering the table itself would
let the planner take the IVFFlat index on `embedding`, which picks its lists
before it filters by owner and can miss rows. The private-layer search
filters on `instance_id`, takes rows with `category` NULL, and leaves out rows
whose content holds `\nAI：`, verbatim transcripts from an early writer. The
journal is searched by the same query embedding over its own IVFFlat index.

A user with no extracted shared memory has none in the prompt until a scan
writes the first. No raw line stands in for it.

**Raw rows are picked from 30 candidates.** They hold the user's own words
to this persona. Nearest first, a row is skipped when:

- its message is already in the history this prompt carries, read by session and
  time from the oldest user message injected;
- it has fewer than 4 letters or digits, the `（群聊）` and `用户：` prefixes not
  counted;
- it is the same line as the query, or as a raw row already taken, once only
  letters and digits are compared, case folded.

The first K left are kept, which may be fewer than K, or none. A row the history
window left out stays recallable.

**Extracted rows** fill a quota by default: the nearest 2 of each category on
text, 1 on voice, however far they are.

**Recalled domains (opt-in).**
[`recall_domains`](model-config.md#tasksembedding--active) lists the shared
domains that chat, and the [world director](#who-else-reads-the-shared-layer),
may recall, out of `romance`, `everyday` and `other`. Without the key every
shared row can be recalled. With it, a shared row outside the list is a row that
does not exist: it takes no place in the per-category recall or in the single
ranking. A user whose shared rows are all outside the list still reads as one
who has rows: the prompt does not say she has just met him. The
[affinity gate](#affinity-gate) and the floors below apply to what is left, so
a listed `romance` still waits for its chemistry tier.

- A stored label is read as [the scan files it](#dreaming): `hobby` is
  `everyday`, and an unknown label or none is `other`.
- A row under one of the seven labels of subjects memory does not keep
  (`sexuality`, `kink` and the others [the table](#dreaming) marks as not
  written), and a shared row that reads
  as `circumstance` or `health`, is never returned, whatever the list. Migration
  `0105` left the latter in the shared layer when their session had no persona.
  A list of all three names is therefore not the same as no key.
- An empty list recalls no shared row.
- The list does not govern `limit`: `[limits]` reads those rows whole, and the
  director's read keeps them. Nor does it change what the scan writes, the
  private layer, or the routes that list, export and delete a user's memories.

**Similarity floors (opt-in).** With
[`[tasks.embedding.recall_floors]`](model-config.md#tasksembeddingrecall_floors--similarity-floors-for-recall-opt-in)
the extracted rows are ranked together, whatever their category: at most 6 on
text and 3 on voice, still grouped by category in the prompt. And a row of
either layer whose similarity to the query is below its floor (`profile` for the
shared rows, `relationship` for the raw lines) is left out, so a turn may recall
nothing at all. The situation memories and the limits answer to no floor.

**Shown by chance (opt-in).** With
[`[tasks.embedding.recall_chance]`](model-config.md#tasksembeddingrecall_chance--shared-memories-by-chance-opt-in)
each shared row that recall has chosen for a turn is shown with a probability.
Every row has a roll of its own, made anew on every turn. A row that loses is
left out of that prompt and nothing takes its place. The probability is

```
min(1, base_max × i / 7 + lift_max × max(fame, 0))
```

where `i` counts the rungs of the bond line from the lowest, so the base rises
in equal steps from `0` to `base_max`. A pair with no affinity row is on tier 1.
With `base_max = 0.7`, the value in the example configuration:

| Bond tier | −3 | −2 | −1 | 1 | 2 | 3 | 4 | 5 |
|-----------|----|----|----|---|---|---|---|---|
| `i` | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 |
| Base | 0 | 0.1 | 0.2 | 0.3 | 0.4 | 0.5 | 0.6 | 0.7 |

- `fame` is the user's [fame](affinity-model.md#fame), one value for all their
  personas. A user with none counts as `0`, and so does a failed read. Fame
  below `0` takes nothing off the base.
- The [affinity gate](#affinity-gate) and the floors come first and choose the
  rows. A pair whose higher tier is 1 is shown no shared row, whatever the
  probability.
- The relationship's raw lines, the situation lines and `[limits]` are not
  rolled. The [views](insights.md#chat-prompt) have a table of their own.
- It applies to 1:1 replies, to the messages she sends on her own, to group
  seats, each by its own bond tier, and to voice.

Without the table every chosen row is shown.

When a search found rows and none was kept, that part of the prompt is left out.
The placeholders (「刚认识，还不了解他」, 「还没有专属记忆，慢慢来」) show only when
the search found nothing for the pair or did not run, and nothing else fills the
section. Shared rows that `recall_domains` leaves out count as found, and so do
rows that all lose their roll. The limits
are not part of that search: a user whose only shared rows
are limits, and who has no view to show, still reads as 「刚认识，还不了解他」
beside a filled `[limits]`.

Each recall that searched writes one `info` log line, `memory recall`, with
counts and no text: per search the rows found, the best similarity, and, up to
where the places were filled, the rows skipped by each rule, withheld by the
gate, below the floor and kept. With `recall_chance`, a turn that recalls from
the shared layer writes a second `info` line, `shared memories rolled`, with the
rows `chosen`, the rows `kept` by the roll and the `probability`.

### `[relationship_memories]`

On a 1:1 prompt (text turns, proactive messages, image-edit replies) the
section reads:

```
[relationship_memories]
他告诉过你的事：
- {situation memory}
- {situation memory}
{opening}
{arc}
- 2026-10-12：{episode summary}
- 2026-10-20：{episode summary}
- 2026-08-15（扮演）：{journal summary}
- 用户：…
```

- The situation lines, under `他告诉过你的事：`: every `circumstance` and
  `health` memory of this relationship, newest first, with no similarity search
  and no affinity gate. They have **600 characters** of their own; a row that
  does not fit in what is left is skipped and the next one is tried. The
  heading is absent when there is no such memory.
- The arc paragraph: the opening and the arc, each on its own line.
- Up to three episodes, the latest by end time, oldest first, each dated by
  its start in the request's timezone (UTC without one).
- Up to two journal moments, the nearest to the turn first, dated by
  `occurred_on`; a `roleplay` moment is marked `（扮演）`.
- The recalled raw lines.
- **Budget: 1,200 characters** for everything after the situation lines. The
  `[world_memories]`, `[world_stories]` and `[character_state]` sections are
  outside it. Over budget, lines go in this order: episodes oldest first, then
  raw lines from the lowest-ranked, then journal moments from the farthest.
  The arc is never cut.
- A relationship with no arc, no episode and no journal moment near the turn
  gets its situation lines and the raw lines, the latter with no budget. With
  none of those either, the placeholder shows when the relationship has no
  recallable line at all, and the section is left out when it has some and none
  fits the turn.

A group seat gets the recalled raw lines, but no situation lines, arc, episodes
or journal. The raw lines are not filtered by subject: a line the user said to
that persona in a 1:1 chat can be among them. A reply in the `emotional`,
`erotic` or `drowsy` tone gets the latest episodes and nothing else of this
section.

### `[limits]`

```
[limits]
他说过的界限（照着做，不要主动提起）：
- 不要叫他宝宝
- 不要提他的前任
```

Every `limit` memory of the user, whichever persona heard it, newest first.
There is no similarity search and no affinity gate: a persona the user has
just met reads the same lines as one at tier 5. The lines have **400
characters**; a row that does not fit in what is left is skipped and the next
one is tried.

The block is appended to the finished prompt of a reply or of a message she
sends on her own, in every tone and on group seats, and is part of the
[voice bootstrap](#voice-turns). It is there under all six values of
`memory_scope`, `none` included, whenever the user has a limit: a caller cannot
switch it off by scope.

### Anniversary lines

Anniversary lines go under `[now]`, after the birthday line, at most two per
turn, the first meeting's first. They read the relationship's recurring `real`
journal rows and need the request's `user_timezone`, like the holiday line:

- `first_meet`, months 1–11: on the same day of the month (clamped to the
  month's end), and only that day: `今天是你们认识满 N 个月的日子。`
- `first_meet`, from 12 months: the yearly date, from six days before it:
  `今天` / `明天` / `N 天后是你们认识满 Y 年的日子。`
- A due `promise` or `shared_plan`, on its day:
  `今天是你们约好的日子：{summary}。`

### Affinity gate

`memory_scope` is the ceiling. Within it, the relationship's current affinity
decides how much reaches the prompt: a persona the user barely knows recalls
nothing of the shared layer but the [limits](#limits), and holds on to few of
the user's lines. The gate reads the bond and chemistry tiers (1–5) of the
time-decayed affinity ([affinity-model.md](affinity-model.md)); a pair with no
affinity row is tier 1 on both lines. It only removes — it never adds what the
scope excludes — and it applies on every injection path: text turns, each group
seat (with that seat's own affinity), voice, and the text half of an image
edit. The parts a voice call froze at its first turn, the views apart, pass
neither a later turn's scope nor this gate ([Voice turns](#voice-turns)).

- **Views** are gated by category ([insights.md](insights.md#chat-prompt)).
- **Shared layer.** K follows the higher of the two tiers: tier 1 recalls
  nothing from this layer, tier 2 half the usual K (rounded up), tier 3 and
  above the usual K. The per-category recall and the single ranking both follow
  it. On top of that, two kinds of memory wait for the chemistry line:

  | `metadata.domain` | Line | From tier |
  |-------------------|------|-----------|
  | `romance` | chemistry | 2 |
  | `sexuality`, `kink` | chemistry | 4 |

  The scan [writes no memory](#dreaming) under the last two labels; the gate
  covers stored rows that carry one. The label is matched trimmed and
  case-insensitively, and every other domain passes on the K ramp alone. In the
  per-category recall a withheld row still counts toward its category's K: the
  search runs once at the usual K and the gate trims its result. In the single
  ranking it takes no place, and on text none of the 30 candidates either.
- **Limits** are not gated.
- **Private layer.** K for the raw lines is the usual K capped at the
  higher tier (text: 1 / 2 / 3 at tiers 1 / 2 / 3+; voice: 1 / 2). Their
  content is not filtered: it is what the user said to this persona. The
  situation lines, arc, episodes, journal and anniversary lines are not gated at
  all; they render at every tier.

### Voice turns

The voice endpoint (`POST /comp/voice/{session_id}/turn/stream`) reads the
same layers through a leaner path — see
[api-reference.md](api-reference.md#post-compvoicesession_idturnstream) for
the request and [model-config.md](model-config.md) for `[tasks.chat_voice]`.

- **Bootstrap snapshot.** Assembled once, on a session's first turn, and
  frozen into `chat_sessions.metadata.voice_bootstrap`; later turns read the
  snapshot, not the tables. Seven parts, in the order they are rendered:

  | Part | Under | Needs, in the first turn's `memory_scope` |
  |------|-------|-------------------------------------------|
  | The user's [views](insights.md#voice) | `[关于他]` | The categories the scope admits |
  | The situation lines, at most 600 characters | `[他告诉过你的事]` | The private layer |
  | The relationship's opening and arc, when it has an arc | `[你们的故事]` | The private layer |
  | The previous voice call's last 8 messages, as a plain transcript | `[上次通话]` | |
  | The lingering effects of the text session the call reads its relationship line from ([API reference](api-reference.md#get-v2compsessionsession_ideffects)) | `[身体状态]` | |
  | The persona's needs at the call's start | `[身体状态]` | |
  | The limits, at most 400 characters | `[limits]` | |

  Each part degrades on its own, and a failed assembly leaves the marker
  unwritten so the next turn retries. The views are filtered again on every
  turn, by that turn's `memory_scope` and tiers. Where the deployment
  [shows them by chance](insights.md#voice), they are rolled once, when the
  snapshot is frozen. The other parts, `[limits]`
  among them, are sent as frozen on every turn of the call, whatever its scope. A
  situation
  memory or a limit deleted during a call is still sent until the call ends. The
  copy stays in the session's metadata after the call, also when the memory is
  deleted or the relationship archived; an [erase](insights.md#erasure) removes
  it.
- **Per-turn recall.** The same `companion_memories` search as text
  (`memory_scope`-gated, cross-layer dedup via `memory_hygiene`) at a much
  smaller K: 1 shared memory per category (3 in all with recall floors) and 2
  raw lines (text uses 2 or 6, and 3), then trimmed by the
  [affinity gate](#affinity-gate) once the pair's affinity, read in parallel
  and time-decayed like text, has landed. It runs inside a 300 ms budget: a
  timeout or search error drops that turn's recall block with a warn log, never
  an error frame. An utterance
  under 4 alphanumeric characters after stripping whitespace and punctuation
  (嗯 / 好啊 / 哈哈) skips recall and the embedding call. Per-turn voice recall
  does not search the journal. `[tasks.chat_voice] recall = false` (default
  `true`) turns recall off and wins over the request's `memory_scope`.
- **Writes go through dreaming.** A live voice turn writes no memory itself:
  no raw-turn row, no affinity evaluation. Its line is read by the
  [views reader](insights.md#when-it-runs), though the turn starts no run. It
  counts toward its relationship's [dreaming](#dreaming) but never scans inline;
  the sweeper scans the relationship once it has gone idle with at least 3 pending
  turns, and a text turn's inline scan reads any voice rows in its range. The
  scan reads the call together with the relationship's text rows and writes
  memories, an episode and journal moments from it exactly as for text; later
  calls and text chats both recall them. `DREAMING_VOICE_DISABLED=1` leaves
  voice sessions out of the scan and stops voice turns from counting. The
  cursor moves by time, so voice rows passed over while the flag is set are
  not read after it is cleared.
- **What a barge-in leaves behind.** An interrupted turn stores the text the
  client reported as actually spoken, not the full generation, so dreaming
  reads what the user *heard*. A turn cut off before the first audible word
  stores only the user's line, because no assistant row is written.

## Archive and erasure

- **`DELETE /comp/instance/{instance_id}/sessions`** archives the
  relationship: its sessions are marked archived, and its private
  `companion_memories` rows, the situation and health memories as well as the
  raw lines, and its rows in `relationship_scan_state`,
  `relationship_episodes`, `relationship_arcs` and `relationship_journal` are
  deleted. Shared memories stay, those learned in this relationship included. A
  relationship restarted on the same instance starts a new scan state and a new
  first meeting.
- **`GET /v2/comp/user/{user_id}/memories`** lists the user's own extracted
  memories (`category` set), of both layers. `instance_id` names the persona a
  private memory belongs to and is `null` for a shared one; `domain` is the
  label as the [table above](#dreaming) files it. A label that is not written
  comes back as itself, trimmed and lower-cased.
- **`DELETE /v2/comp/user/{user_id}/memories/{memory_id}`** lets the owner
  delete one of them, of either layer. It leaves a tombstone on
  `GET /svc/v1/rows/deletions` for mirrors
  ([Insights → Exports and deletions](insights.md#exports-and-deletions)). A
  memory that migration `0105` moved to the private layer is deleted the same
  way; the tombstone the migration wrote for it stands, and no second one is
  written.
- **Raw-turn rows** (`category` NULL), which hold the user's messages verbatim,
  are not listed and cannot be deleted one at a time (`404`). Deleting a memory
  leaves the lines it came from, and the persona they were said to can still
  recall them.
- **The arc, the episodes and the journal** can hold the same fact as a deleted
  memory, and the prompt reads them. No route deletes them short of an archive
  or an erase.
- **`GET /svc/v1/memories/changes`** exports the extracted shared memories.
  Private memories are in no export.
- **`POST /svc/v1/users/{user_id}/erase`** deletes the user's memories in both
  layers, the four relationship tables of their persona instances, and the
  bootstrap copies their voice sessions froze
  ([Insights → Erasure](insights.md#erasure)).
- `relationship_scan_events` survives an archive and an erase: it holds counts,
  ids, the model and status names, no text of the user's.

## Design specs

- [2026-12-24-memory-3-0-design.md](superpowers/specs/2026-12-24-memory-3-0-design.md) — the shared and private layers, the domains, situation and limits in the prompt
- [2026-10-28-memory-2-dreaming-plus-design.md](superpowers/specs/2026-10-28-memory-2-dreaming-plus-design.md) — dreaming, the arc, the journal and their place in the prompt
- [2026-08-09-voice-memory-bootstrap-recall-design.md](superpowers/specs/2026-08-09-voice-memory-bootstrap-recall-design.md) — the voice bootstrap and per-turn recall
- [2026-08-09-voice-dreaming-ingestion-design.md](superpowers/specs/2026-08-09-voice-dreaming-ingestion-design.md) — voice rows in dreaming
- [2026-12-22-memory-recall-cleanup-design.md](superpowers/specs/2026-12-22-memory-recall-cleanup-design.md) — what recall skips, the single ranking and the similarity floors
- [2026-11-12-activity-sub-session-design.md](superpowers/specs/2026-11-12-activity-sub-session-design.md) — a date's one episode and journal rows, and date turns kept out of raw-turn memory and dreaming
- [2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md](superpowers/specs/2026-12-26-v3-3-2-recall-domains-view-rotation-scan-basis-and-no-contraception-design.md) — the recalled domains, limits in every scope, the check of `basis`
- [2026-12-26-injection-by-chance-and-view-sources-design.md](superpowers/specs/2026-12-26-injection-by-chance-and-view-sources-design.md) — the roll on recalled shared memories

## Source

- `crates/eros-engine-core/src/memory_domain.rs` — the domains, their labels, and the layer each belongs to
- `crates/eros-engine-core/src/scope.rs` — `memory_scope` and the affinity gate
- `crates/eros-engine-core/src/chance.rs` — the probability a shared row is shown with
- `crates/eros-engine-store/src/memory.rs` — `MemoryRepo`: `companion_memories` writes and search
- `crates/eros-engine-server/src/memory_hygiene.rs` — the rules for a recalled raw line, and the dedup across layers
- `crates/eros-engine-store/src/scan_state.rs`, `episode.rs`, `arc.rs`, `journal.rs`, `scan_event.rs` — the relationship tables: cursor and claims, episodes and the segment read, the arc, the journal (including the engine's own rows), the event rows
- `crates/eros-engine-llm/src/voyage.rs` — native Voyage client
- `crates/eros-engine-llm/src/embedding.rs` — `EmbeddingRouter` + OpenRouter-compatible client
- `crates/eros-engine-server/src/pipeline/post_process.rs` — the raw-turn writer; counts each text turn toward dreaming
- `crates/eros-engine-server/src/pipeline/dreaming/` — dreaming: triggers and sweeper (`mod.rs`), the scan and the arc rewrite (`scan.rs`), reply parsing and guards (`parse.rs`), the transcript (`render.rs`)
- `crates/eros-engine-server/src/relationship_context.rs` — loads the arc, episodes, journal, situation lines and limits for a turn, holds their budgets, and renders `[relationship_memories]`
- `crates/eros-engine-server/src/pipeline/activity.rs` — a date's settlement: its episode and journal rows ([Activities](activities.md#memory))
- `crates/eros-engine-server/src/anniversary.rs` — the anniversary lines
- `crates/eros-engine-server/src/backfill.rs` — the `backfill-dreaming` subcommand
- `crates/eros-engine-server/src/pipeline/handlers.rs` — recall and prompt injection, `[limits]` included
- `crates/eros-engine-server/src/pipeline/voice.rs` — the voice bootstrap snapshot and per-turn recall
- `crates/eros-engine-server/src/routes/user_rows.rs` — the owner's list and delete
- `crates/eros-engine-store/migrations/0000_baseline.sql` — `companion_memories` and its indexes, and the five relationship tables
- `crates/eros-engine-store/migrations/0105_memory_layers.sql` — `companion_memories_extracted_owner_idx`, and the move of stored situation and health rows to the private layer
