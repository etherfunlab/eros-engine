# Model config

[English](model-config.md) · [中文](model-config.zh.md)

LLM model selection for the engine lives in a TOML file loaded at server start. Per-task model + parameters, with optional per-tier overrides on top.

## Where it lives

- Default path: `examples/model_config.toml` (relative to the working directory). The file under `examples/` is an illustrative template — adapt it to your own needs (or point `MODEL_CONFIG_PATH` at your own file).
- Override: `MODEL_CONFIG_PATH` environment variable (single file), or `MODEL_CONFIG_DIR` (directory mode, below). The two are mutually exclusive — setting both is a boot error.
- Loaded once at server start by `eros-engine-server/src/main.rs` (`resolve_config_source` → `ModelConfig::from_toml_file` / `from_toml_dir`). For library embedders, `ModelConfig::load()` in `crates/eros-engine-llm/src/model_config.rs` does the same resolution with the same default path (`examples/model_config.toml`).
- Held as `Arc<ModelConfig>` in `AppState`; shared across all chat / post-process turns
- The server also calls `dotenvy::dotenv()` at startup, so `cp .env.example .env` works for the quickstart without an explicit `source .env`

## Directory mode

`MODEL_CONFIG_DIR` points at a directory whose `.toml` files are merged into one config at boot — for splitting a large config by section, not for layering:

- Only the directory's top level is read (no recursion); dotfiles and non-`.toml` entries are skipped. A directory with no `.toml` files is a boot error.
- Files are parsed independently and merged; load order is filename byte order (order can't change the result — duplicates are errors — it only keeps messages deterministic).
- `[defaults]` and each `[tasks.<name>]` must come from exactly one file. A section defined twice fails boot naming both files: `model_config merge failed: [tasks.chat_companion] in chat.toml already defined in base.toml`. There is no override or precedence between files.
- `[model_presets]` is one whole section, like `[providers]`: every preset lives in one file, and a task in any file may name one.
- On success the server logs the merged file list: `model_config: loaded from dir` with the directory, filenames, and count.
- The published Docker image bakes `MODEL_CONFIG_PATH` (`docker/Dockerfile`). To use directory mode in that image, clear it alongside your dir: `-e MODEL_CONFIG_PATH= -e MODEL_CONFIG_DIR=/etc/eros/model.d` (an empty value counts as unset).

Example split:

```toml
# defaults.toml
[defaults]
fallback_model       = "x-ai/grok-4.20"
fallback_temperature = 0.5

# chat.toml
[tasks.chat_companion]
model = "provider/chat-model"

# memory.toml
[tasks.dreaming_scan]
model = "provider/extract-model"
[tasks.arc_rewrite]
model = "provider/extract-model"
```

A full working split is [`examples/model_config.d/`](../examples/model_config.d/): the bundled `examples/model_config.toml` cut into one file per subsystem (`providers`, `presets`, `chat`, `chat_vision`, `views`, `memory`, `decision`, `affinity`, `group`, `world`, `embedding`). It is the same config, and a test keeps the two equal. Run it with `MODEL_CONFIG_PATH= MODEL_CONFIG_DIR=examples/model_config.d`.

## Schema

```toml
[defaults]
fallback_model       = "x-ai/grok-4.20"   # used when a task has no model and no per-task fallback
fallback_temperature = 0.5
fallback_max_tokens  = 200

[model_presets.<name>]                      # optional — a model + fallback pair named once; see "Model presets"
model        = "<provider>/<model-id>"      # required; the same three forms as a task's model
fallback     = ["<provider>/<model-id>"]    # optional

[tasks.<name>]
model        = "<provider>/<model-id>"      # optional — absent falls through to [defaults].fallback_model, then the compiled-in default; also accepts an array (round-robin) or table (weighted) — see "Primary model selection"
fallback     = "<provider>/<model-id>"      # optional secondary model
model_preset = "<name>"                     # optional — takes the place of model and fallback; never together with them
temperature  = 0.85                         # optional, falls back to defaults.fallback_temperature
max_tokens   = 600                          # optional, falls back to defaults.fallback_max_tokens
top_p              = 0.9                    # optional, (0.0, 1.0]  — omitted from the request when unset
frequency_penalty  = 0.4                    # optional, [-2.0, 2.0] — omitted when unset
presence_penalty   = 0.2                    # optional, [-2.0, 2.0] — omitted when unset
repetition_penalty = 1.15                   # optional, (0.0, 2.0]  — omitted when unset; 1.0 is the no-op identity
timeout_secs       = 60                     # optional, 1..=3600 — the task's deadline; see "Deadlines"
allow_traits = ["tag_a", "tag_b"]           # optional, prompt-trait allow-list (three-state)
description  = "free-form note"             # optional, documentation only — not consumed by code

# Tier sub-tables are read by `chat_companion` and `chat_output_filter` ONLY —
# see "Tier blocks are limited to two tasks" below.
[tasks.chat_companion.tiers.<tier>]
model        = "<provider>/<model-id>"      # optional, overrides task-level model for this tier
fallback     = "<provider>/<model-id>"      # optional, overrides task-level fallback for this tier
model_preset = "<name>"                     # optional, takes the place of this tier's model and fallback
allow_traits = ["tag_a"]                    # optional, overrides task-level allow_traits for this tier
```

#### Tier blocks are limited to two tasks

Only two resolvers ever take a tier: `chat_companion`'s (the chat reply) and
`chat_output_filter`'s. Every other task resolves tier-free, so a
`[tasks.<other>.tiers.<tier>]` block could never be selected no matter what it
contains.

**The engine refuses to boot on such a block** rather than let it silently
no-op (issue #215) — the whole block, not just `filter_prompt`, since `model`,
`fallback`, `allow_traits`, `retry_depth`, `trigger` and `timing` are equally
unreachable there. The fix is to move the settings up to `[tasks.<other>]`, or
delete the block; it was never doing anything either way.

Field details:

| Field | Type | Required | Notes |
|---|---|---|---|
| `defaults.fallback_model` | `String` | no | Hard fallback if the task config provides no model. If still missing, code uses the compiled-in default `x-ai/grok-4.20`. |
| `defaults.fallback_temperature` | `f64` | no | Same precedence; compiled-in default `0.5`. |
| `defaults.fallback_max_tokens` | `u32` | no | Same precedence; compiled-in default `200`. |
| `tasks.<name>.model` | `String` \| `Array<String>` \| `Table<String,f64>` | no | Primary model. String = fixed; array = round-robin; table = weighted random. Absent (or empty) falls through to `defaults.fallback_model`, then the compiled-in default — a `[tasks.<name>]` block with no `model` key parses and boots. Exception: a present `[tasks.chat_voice]` block requires a single fixed, non-empty id and refuses to boot otherwise. See "Primary model selection". |
| `tasks.<name>.fallback` | `String` | no | Secondary model used by `OpenRouterClient` if the primary call fails. |
| `tasks.<name>.model_preset` | `String` | no | Name of a `[model_presets]` entry that supplies this block's `model` and `fallback`. A block that sets it writes neither key itself. Also valid in a tier block; not valid on `[tasks.embedding]`. See "Model presets". |
| `model_presets.<name>.model` | `String` \| `Array<String>` \| `Table<String,f64>` | yes | The preset's primary model, in any of the three forms `tasks.<name>.model` takes. |
| `model_presets.<name>.fallback` | `String` \| `Array<String>` | no | The preset's fallback chain. |
| `tasks.<name>.retry_depth` | `u32` | no | Truncates the resolved `fallback` chain: primary + at most this many fallbacks are ever tried. Defaults: `2` for tasks resolved by the generic `resolve()` (`chat_companion` included; per-tier override allowed), `1` for the single-purpose tasks — see "Fallback truncation (`retry_depth`)". |
| `tasks.<name>.temperature` | `f64` | no | Per-task sampling temperature. No per-tier override. |
| `tasks.<name>.max_tokens` | `u32` | no | Per-task token cap. No per-tier override. |
| `tasks.<name>.top_p` | `f32` | no | Nucleus-sampling probability mass. Valid on **every task except `embedding`**; task-level only — tiers inherit it, no per-tier override, no `[defaults]` fallback. Legal range `(0.0, 1.0]`; out of range or non-finite refuses to boot. Absent ⇒ the `top_p` wire param is omitted, not sent with a default. |
| `tasks.<name>.frequency_penalty` | `f32` | no | OpenAI-style frequency penalty. Same scoping as `top_p`. Legal range `[-2.0, 2.0]`; absent ⇒ omitted from the wire request. |
| `tasks.<name>.presence_penalty` | `f32` | no | OpenAI-style presence penalty. Same scoping as `top_p`. Legal range `[-2.0, 2.0]`; absent ⇒ omitted from the wire request. |
| `tasks.<name>.repetition_penalty` | `f32` | no | Repetition penalty — the knob for degenerate tail repetition, which `temperature` cannot address (looping is characteristic of near-greedy decoding, so lowering temperature pushes the wrong way). Same scoping as `top_p`. Legal range `(0.0, 2.0]`, `1.0` being the no-op identity; absent ⇒ omitted from the wire request. |
| `tasks.<name>.timeout_secs` | `u64` | no | The task's deadline in seconds, on every LLM task. Task-level only. `1..=3600`; anything else refuses to boot. The default, and what one deadline covers, differ by task. See "[Deadlines](#deadlines)". |
| `tasks.<name>.allow_traits` | `Array<String>` | no | Prompt-trait allow-list for this task (three-state: absent = no gating; `[]` = drop all traits; `["a","b"]` = whitelist). Used when no matching tier block is found. |
| `tasks.<name>.tiers.<tier>` | sub-table | no | Per-tier overrides. May set `model`, `fallback` (or `model_preset` in place of the two), `allow_traits`, and/or `retry_depth`. Does not override `temperature`, `max_tokens`, `top_p`, `frequency_penalty`, `presence_penalty`, or `repetition_penalty` — all six are task-level only. **`<name>` may only be `chat_companion` or `chat_output_filter`** — every other task resolves without a tier, and a tier block under one refuses to boot (see above). |
| `tasks.chat_companion.input_filter` | `bool` \| `f64` | no | Global trigger for the user-input rewrite filter. Task-level only on `chat_companion` (no per-tier override). `false`/absent = off, `true` = every turn, `0.8` = ~80% of turns (a number outside `[0.0, 1.0]` is rejected). See "`input_filter`". |
| `tasks.chat_companion.vision_models` | `Array<String>` | no | Reply models that read a picture the user sends themselves, by bare model id. Task-level only on `chat_companion` (no per-tier override). Absent or empty = none. See "[A reply model that reads the picture itself](#a-reply-model-that-reads-the-picture-itself)". |
| `tasks.chat_companion.tones` | table | no | Chat tones: `{ emotional = <f64>, focused = <f64>, erotic = <f64>, mean = <f64>, drowsy = <f64> }`, each a probability in `[0.0, 1.0]`. Task-level only on `chat_companion` (no per-tier override). Each key absent or `0` = that tone off; a value out of range or a tone name other than those five refuses to boot. See "`tones`". |
| `tasks.chat_companion.styles` | `Array` of `{ tones, text }` | no | Lines of the deployment's own for a chat reply's system prompt, by tone. Task-level only on `chat_companion` (no per-tier override). Absent = none. See "[Styles](#styles)". |
| `tasks.chat_companion.history_rows` | `u32` | no | Rows of history sent with a chat reply, the turn's own row included. Default `3`, `1..=60`; outside refuses to boot. Task-level only on `chat_companion` (no per-tier override). See "[`history_rows`](#history_rows--the-replys-history-chat-task-only)". |
| `tasks.chat_companion.open_timeout_secs` | `u64` | no | Seconds to wait for a streamed reply to open, whichever task streams it. Default `20`, `1..=3600`; outside refuses to boot. Read on `chat_companion` only. See "[Deadlines](#deadlines)". |
| `tasks.pde_wardrobe.wait_secs` | `u64` | no | Seconds a text reply waits for the wardrobe steward. Default `2`, `1..=3600`; outside refuses to boot. Read on `pde_wardrobe` only. See "[the wardrobe steward](#taskspde_wardrobe--the-wardrobe-steward-opt-in)". |
| `tasks.<name>.description` | `String` | no | Documentation field, ignored by code. |

**`defaults.ignore_providers` and `defaults.provider_sort` are removed.** A
leftover key of either name refuses to boot with a migration message
pointing at the `[[providers.<name>.body]]` replacement — see "custom body
parameters" under `[providers]` below.

### `[providers]` — custom chat/embeddings endpoints (opt-in)

```toml
[providers]
venice     = { chat = "https://api.venice.ai/api/v1/chat/completions" }
demonroute = { chat = "https://api.demonroute.com/v1/chat/completions" }
mixed      = { chat = "https://x/v1/chat/completions", embeddings = "https://x/v1/embeddings" }
local      = { embeddings = "http://127.0.0.1:8080/v1/embeddings" }

[providers.proxy]           # TOML section form works too
chat    = "https://proxy.internal/v1/chat/completions"
headers = { "X-Team" = "companion", "X-Env" = "prod" }
```

Each entry is a table with up to five keys — `chat` (an OpenAI-compatible
chat-completions URL), `embeddings` (an OpenRouter-compatible embeddings
URL — see [`https://openrouter.ai/docs/api_reference/embeddings`](https://openrouter.ai/docs/api_reference/embeddings)
for the wire shape), `headers` (sent verbatim on every request to this
entry's endpoints), `body` (the rules below), and `web_search`
([below](#web-search)). **A plain-string value is rejected**: the pre-0.9.4
shape (`venice = "https://…"`) was dropped with no compatibility layer, and
the boot error names the table form. `deny_unknown_fields` applies — an
unknown key, an empty table, or an empty URL string also refuses the load.

Declares additional endpoints alongside the built-in OpenRouter client.
Reference one by suffixing a model slug anywhere a `model` / `fallback`
accepts one (any shape — fixed, round-robin, weighted) on a chat-shaped
task, or on `[tasks.embedding]`'s model fields for embeddings:

```toml
[tasks.chat_companion]
model = "venice-uncensored@venice"   # served by [providers].venice.chat
fallback = ["x-ai/grok-4.20"]        # no suffix → built-in OpenRouter

[tasks.embedding]
model = "bge-m3@local"               # served by [providers].local.embeddings
```

Rules, all enforced at boot (the engine refuses to boot on any violation):

- **Names** match `[a-z0-9_]+`. `voyage` stays reserved — its native API is
  not the OpenRouter-compatible embeddings format this mechanism speaks, and
  `$VOYAGE_API_KEY` already belongs to the built-in native Voyage client.
  `byok` is reserved too, because `@byok` labels bring-your-own-key hops in
  audit records (see [byok.md](byok.md)). `openrouter` is a valid, declarable name: it doesn't add a separate
  provider, it **overrides the built-in OpenRouter endpoint URLs** per key
  (see below).
- **URLs** are complete and posted verbatim — no path joining. A provider
  referenced from a chat-shaped task must declare `chat`; one referenced
  from `[tasks.embedding]` must declare `embeddings`. A miss on either
  refuses to boot, naming the slug, the entry, and the missing key.
- **`headers`** (optional) is a table sent verbatim on every request to this
  entry's endpoints (both `chat` and `embeddings`). `Authorization` and
  `Content-Type` are engine-owned and refuse the load if declared
  (case-insensitive) — a silently overridden `Authorization` is the worst
  kind of footgun. Every other name/value must be valid HTTP header material
  or the load refuses. A value may carry non-ASCII characters (`App³`); it is
  sent as its UTF-8 bytes. A line break is refused.
- **API key** comes from the environment as `<NAME_UPPERCASED>_API_KEY`
  (`venice` → `$VENICE_API_KEY`, `demonroute` → `$DEMONROUTE_API_KEY`), one
  key covering both the `chat` and `embeddings` endpoints of that entry,
  required only for providers actually referenced by some model slug. Declared-but-unreferenced entries need no
  key. `openrouter` keeps using the existing `$OPENROUTER_API_KEY` — the
  naming convention degenerates to the var that already exists.
- **Model ids are the provider's own slugs**, sent verbatim — the engine
  never translates model names between providers.
- A literal `@` inside a model id is escaped `\@`. In a TOML double-quoted
  string that is written `"weird\\@vendor/m"`; at most one unescaped `@` per
  slug.
- **Model-keyed tables use bare ids**: `model_name_display_override`,
  `output_regex` `models`, and `output_filter` trigger `models` match on the
  id *without* `@provider`.
- **Wire shape**: custom providers receive a strict OpenAI-compatible
  subset plus exactly this entry's own declared `headers` and any
  `[[providers.<name>.body]]` rules declared on that same entry (see
  below), never the OpenRouter attribution headers.
- **Audit**: rows served by a custom provider record
  `model = "<upstream echo>@<name>"` and the provider's own `generation_id`
  verbatim — a `generation_id` join against OpenRouter's logs misses for
  those rows, and the `model` column says why.
- Under `MODEL_CONFIG_DIR`, `[providers]` merges as one whole top-level key
  (like `[defaults]`, unlike `[tasks]`): all providers live in one file.

#### Built-in endpoint overrides via `[providers].openrouter`

```toml
[providers.openrouter]
embeddings = "http://my-proxy/v1/embeddings"
headers    = { "HTTP-Referer" = "https://eros.example", "X-OpenRouter-Title" = "Eros" }
```

- Each present key (`chat` and/or `embeddings`) overrides that built-in URL;
  each absent key keeps the built-in default
  (`https://openrouter.ai/api/v1/chat/completions` /
  `https://openrouter.ai/api/v1/embeddings`). This partial-override rule is
  unique to `openrouter` — for ordinary entries a missing key is a boot
  error when referenced, because there is no built-in default to fall back
  to.
- The override changes the URL **only**. Traffic through it remains the
  full OpenRouter wire (`session_id`, `metadata`), and any
  `[[providers.openrouter.body]]` rules (see below) merge into the request
  body — unlike custom providers, which keep receiving the strict OpenAI
  subset.
- **Attribution headers now live here, and nowhere else.** No
  `[providers.openrouter]` entry, or one without `headers`, means no
  attribution headers are sent. The `OPENROUTER_APP_REFERER` /
  `OPENROUTER_APP_TITLE` / `OPENROUTER_APP_CATEGORIES` env vars are
  **soft-deprecated**: a still-set value is silently ignored, never a boot
  error — re-declare the same headers under `[providers].openrouter.headers`
  instead (see [`llm-audit.md`](llm-audit.md) for the header/purpose
  mapping).
- The API key stays `$OPENROUTER_API_KEY`.
- **`OPENROUTER_BASE_URL` no longer exists as an env var.** The only
  override mechanism is `[providers].openrouter.chat` /
  `[providers].openrouter.embeddings`. A still-set `OPENROUTER_BASE_URL` is
  not read and causes no boot error — it's just an unrelated env var now.
- `voyage` remains undeclarable in `[providers]` (see above).

<a id="web-search"></a>
#### `web_search` — let replies search the web

```toml
[providers.openrouter]
web_search = "exa"          # the engine of OpenRouter's search tool

[providers.venice]
chat       = "https://api.venice.ai/api/v1/chat/completions"
web_search = "venice"       # this endpoint reads Venice's search parameters
```

A 1:1 text turn sent with [`web_search: true`](api-reference.md#web-search) may search
when the entry that serves the reply has this key. Without it an entry never searches.

- On `openrouter` the value is an engine: `exa`, `parallel`, `perplexity`, `firecrawl`,
  `native` or `auto`. The last two use a model's own search where it has one, at that
  model's price and with its own results; a named engine is the same for every model.
  See [OpenRouter's documentation](https://openrouter.ai/docs) for what each costs and needs.
- On any other entry the one value is `"venice"`, and the entry must declare `chat`.
- Any other value refuses to boot.

On OpenRouter a search brings back up to three pages; on Venice the provider decides how
many. The hop that may search gets one more paragraph in its system prompt, telling her to look
things up only when she cannot answer without, and in her own words. The pages count as
input tokens. The provider charges for the search inside the call, so it is part of
`usage.cost` in `engine.llm_generations`.

The engine adds its parameters after the body rules are merged: `tools` gains an item, and
`venice_parameters` keeps the other keys a rule set. A rule that turns on a provider's search
by itself is outside all this: it applies to every call it matches, and the pages found are
not collected as `sources` on a turn that did not ask.

A model without tool support refuses OpenRouter's search tool with a `404`. The engine asks it
again without the search before moving down the chain, so such a model costs one extra round
trip on each turn that asks for a search.

#### `[[providers.<name>.body]]` — custom body parameters

Deployer-defined JSON merged into the chat/completions request body, per
task. `params` is passed through verbatim (TOML → JSON) — the engine never
interprets it. A rule is scoped in four ways, and applies when all of them
match:

| Scope | Matches | When absent |
|---|---|---|
| the provider the rule is declared on | the calls that provider serves | — |
| `tasks` | the call's engine task name (exact, case-sensitive; see the task table below) | every task |
| `tones` | the tone a chat reply is written in | every call |
| `models` | the model id of the request being sent | every model |

Rules apply in declaration order,
later rules win on key conflicts, and merged params win over engine-built
fields: **every** engine-built wire field loses to a body param —
`temperature`, `max_tokens`, and the four sampling knobs (`top_p`,
`frequency_penalty`, `presence_penalty`, `repetition_penalty`) included.

Reasoning control is a body rule and nothing else — there is no per-task
`reasoning` key (a `[tasks.*].reasoning` key refuses to boot with the
replacement spelled out). The example switches it off for every task on
the provider: several of its models reason unless told not to, and
reasoning tokens count against a task's `max_tokens`:

```toml
[[providers.openrouter.body]]
params = { reasoning = { enabled = false } }
```

`params.reasoning` is OpenRouter's own `reasoning` object, passed through
verbatim — `{ exclude = true }` keeps it generated but hidden, `{ effort =
"low" }` and friends work the same way. Add `tasks` to scope it; a later
rule that names a task replaces `reasoning` for that task, which is how the
example keeps the group director's reasoning on. Tiers inherit whatever
their task gets.
`model`, `messages`,
and `stream` are engine-owned and refuse to boot. A rule naming `embedding`
warns and never applies (that call builds its own body and takes no
chat-shaped parameters). Custom providers must declare `chat` to use body
rules; the reserved `openrouter` entry may declare rules alone.

**`tasks` matches by exact string, not by chain.** The relationship scan's two
calls carry different task names: `dreaming_scan` for the scan and
`arc_rewrite` for the rewrite of the arc that every fourth episode starts (see
the task table below). `ChatRequest::task` is config routing only: it scopes
body rules and keys `llm_generations.task`, and is never sent to the provider.
A rule with `tasks = ["dreaming_scan"]` scopes to the scan only; it does not
apply to the rewrite, and there is no boot warning, because `arc_rewrite` is a
known task name, just not the one the rule lists. If a rule is meant to cover
both calls, list both: `tasks = ["dreaming_scan", "arc_rewrite"]`. A rule
naming a task the engine does not know, a retired one included, warns at boot
and applies to nothing.

Weigh the trade-off before reaching for a body rule instead of the task
block: rules are **provider-scoped** while a `fallback` chain crosses
providers, so a task whose primary and fallback live on different
`[providers]` entries needs the same param declared twice and the two can
silently diverge; and `params` is unschema'd passthrough, so a misspelled key
is never caught. Prefer `[tasks.<name>]` for anything it can express, and keep
body rules for what it cannot (vendor-specific fields, OpenRouter routing
prefs).

```toml
[providers.venice]
chat = "https://api.venice.ai/api/v1/chat/completions"

[[providers.venice.body]]
tasks  = ["chat_companion", "chat_output_filter"]
params = { venice_parameters = { include_venice_system_prompt = false } }

[[providers.openrouter.body]]
params = { provider = { ignore = ["some-bad-provider"], sort = "price" } }
```

The second example is the replacement for the removed
`[defaults].ignore_providers` / `[defaults].provider_sort` keys: OpenRouter
routing prefs are now ordinary body params (bare OpenRouter provider slugs,
no `@openrouter` suffix), scopable per task like any other rule. The old
keys refuse to boot with this migration message. The removed keys also fed
the `chat_vision` body; since body rules now cover vision too, an
untargeted rule like the one above reaches the vision call as well — scope
it with `tasks` if you want routing prefs on chat only.

`chat_vision` is covered even though it is not a chat/completions task: its
describe call builds its own body, but that body runs through the same
merge, so a rule reaches the vision pre-stage too.

```toml
[[providers.openrouter.body]]
tasks  = ["chat_vision"]
params = { reasoning_effort = "none" }
```

This matters because some models ignore `reasoning = { enabled = false }`,
reason anyway, and bill for it — `reasoning_effort` is a separate top-level
field, not part of the `reasoning` object, and a body rule carries both.
Vision's `messages` is a block array (text + `image_url`) rather than the
chat shape, but `messages` is engine-owned and refused at boot, so no rule
can flatten it.

The group director takes its reasoning from a body rule too; there is no
separate key:

```toml
[[providers.openrouter.body]]
tasks  = ["group_director"]
params = { reasoning = { effort = "medium" } }
```

Reasoning tokens count against the task's `max_tokens`, so bound reasoning
through the rule (`effort` or `reasoning.max_tokens`). Reasoning text streams
to the client as `reasoning` frames; `reasoning = { exclude = true }`
keeps the thinking but returns no text. See [group-chat.md](group-chat.md).

**`tones` scopes a rule to chat replies of given tones.** A chat reply
(`chat_companion`) is written in one of the tones `default`, `emotional`,
`focused`, `erotic`, `mean` and `drowsy` (see `tones` under
`[tasks.chat_companion]`). A rule with `tones` applies only to a reply
written in one of them; a reply with no tone drawn counts as `default`, and
so does every group speaker's reply and the text sent with an edited
picture. `tones` and `tasks` must both match. Every other task carries no
tone, so a rule with `tones` never reaches it. An unknown tone or an empty
list refuses to boot.

```toml
[[providers.openrouter.body]]
tasks  = ["chat_companion"]
params = { reasoning = { effort = "medium" } }

[[providers.openrouter.body]]
tones  = ["emotional", "erotic", "drowsy"]
params = { reasoning = { enabled = false } }
```

**`models` scopes a rule to given models.** It lists bare model ids, with no
`@provider` suffix, and each is compared exactly with the id in the request
being sent, so a fallback attempt is matched as itself. An absent or empty list
matches every model. Models do not name their reasoning levels alike: what one
calls `medium` another may call `high`. A rule per model gives each its own
middle level:

```toml
[[providers.openrouter.body]]
tasks  = ["chat_companion"]
models = ["provider/model-a"]
params = { reasoning = { effort = "medium" } }

[[providers.openrouter.body]]
tasks  = ["chat_companion"]
models = ["provider/model-b"]
params = { reasoning = { effort = "high" } }
```

The tones that come with a reply (the 1:1 turn, `/open`, `/events`,
`/life-choices`) are the ones the engine draws for it. The reply's own
reasoning streams to the client as `reasoning` frames carrying the reply's
`message_id`; see [api-reference.md](api-reference.md).

### `model_name_display_override` (chat task only)

Controls the `model` value sent to clients in chat SSE `meta` frames. Affects
**only** the client display — never the OpenRouter request, the persisted
assistant row, or usage logging. Task-level on `[tasks.chat_companion]`; every
tier inherits it. Setting it on other tasks parses but has no effect.

| Form | Example | Behavior |
|---|---|---|
| `false` *(default when absent)* | `false` | `model` is **omitted** from the frame |
| `true` | `true` | the real model id is sent (pre-0.x behavior) |
| string | `"Aria"` | always sends `"Aria"` |
| array | `["Aria","Nova"]` | random pick per bubble (re-randomizes on replay) |
| map | `{ "deepseek/x" = "Aria", default = "Companion" }` | maps the real id to a name; `default` when unlisted; omit if no `default` |

Because the display name is never persisted, the **array** form re-randomizes on
history replay; `bool`/`string`/`map` are deterministic.

On a BYOK hop (see [byok.md](byok.md)) the override is not read: `meta.model`
is always the hop's real model id, on the live stream and on replay. The
override applies to the deployment's own hops only, including the ones a BYOK
turn falls back to.

### `output_filter` — second-pass reply rewrite (chat task only)

Passes the completed chat reply through a second LLM before the client sees it. The
filter is **off by default** and has no effect unless explicitly enabled.

#### Turning the filter on

`output_filter` on `[tasks.chat_companion]` takes `false`, `true` or `"inline"`. `true` runs
the second model this section describes; `"inline"` has the reply model soften its own reply
instead ([below](#inline--softening-by-the-reply-model)). Any other value refuses to boot. It
acts as a task-level default, which any tier sub-table may override:

```toml
[tasks.chat_companion]
output_filter = true              # task-level default; applies when no matching tier block exists

[tasks.chat_companion.tiers.gold]
output_filter = true              # per-tier override; takes precedence over the task default

[tasks.chat_companion.tiers.free]
output_filter = "inline"          # this tier's reply model softens its own reply
```

Resolution follows the same precedence as every other `chat_companion` field:

```
matched tier block > task default block
```

The compiled-in default when neither sets `output_filter` is `false`.

#### Gating rules

The filter runs for a given turn only when **all** of the following hold:

1. `output_filter` resolves to `true` for the active tier (per the precedence above).
2. `[tasks.chat_output_filter]` is present in the config.
3. The resolved `filter_prompt` for the active tier is non-blank.
4. Any `trigger` predicates that are present all pass (see below).

If any condition is unmet the filter is **inert** — the original reply is delivered unchanged.

#### `[tasks.chat_output_filter]` fields

```toml
[tasks.chat_output_filter]
model        = "openai/gpt-5.4-nano"
fallback     = ["google/gemini-3.1-flash-lite", "z-ai/glm-4.7-flash"]
retry_depth  = 1     # fallbacks to try on filter failure (default 1 = primary + first fallback)
temperature  = 0.3
max_tokens   = 400
filter_prompt = """
Rewrite the assistant reply below per <your policy>. Output only the rewrite.
"""
# trigger: AND of the predicates you specify; omit all ⇒ filter every turn.
trigger      = { random = 0.3, models = ["x/y"], traits = { any = ["nsfw_boost"], when = "present" } }
timing       = "after_extract"   # or "before_extract"

[tasks.chat_output_filter.tiers.gold]
filter_prompt = "..."            # any field is optional; falls back to the default block
```

**Recommended models for `chat_output_filter`:**

- **Primary**: `openai/gpt-5.4-nano` — fast, stable filtered output.
- **DO NOT** use `openai/gpt-4.1-nano` as the filter model — empirically returns `"对不起，无法满足你的要求"`-style refusals with HTTP 200. The validity gate below catches them and walks to the next model, so each refusal costs a wasted hop.
- **Recommended fallback**: `google/gemini-3.1-flash-lite` — a failure surfaces as a proper error response (non-200), letting the engine's fail-open path kick in and emit the original reply.
- **Cost-saving fallback**: `z-ai/glm-4.7-flash` — cheaper, similar fail-mode profile.
- **DO NOT** use `anthropic/claude-haiku-4.5` for the filter — its input tolerance for NSFW (great for extraction) does NOT extend to output; the safety alignment on the output side is strict enough that the filter LLM often refuses to produce rewritten text at all.

| Field | Type | Default | Notes |
|---|---|---|---|
| `model` | `String` \| `Array` \| `Table` | — | Primary filter model. Accepts the same three shapes as `chat_companion.model`. |
| `fallback` | `String` \| `Array<String>` | — | Fallback chain for the filter call. |
| `retry_depth` | `u32` | `1` | Number of `fallback` entries the filter may try before giving up. `0` = primary only; `1` = primary + first fallback (default). |
| `temperature` | `f64` | `defaults.fallback_temperature` | Sampling temperature for the filter model. **Task-level only — no per-tier override** (same as every other task). |
| `max_tokens` | `u32` | `defaults.fallback_max_tokens` | Token cap for the filter response. **Task-level only — no per-tier override.** |
| `top_p` | `f32` | absent | Nucleus sampling, `(0.0, 1.0]`. Omitted from the request when unset. |
| `frequency_penalty` | `f32` | absent | OpenAI-style frequency penalty, `[-2.0, 2.0]`. Omitted when unset. |
| `presence_penalty` | `f32` | absent | OpenAI-style presence penalty, `[-2.0, 2.0]`. Omitted when unset. |
| `repetition_penalty` | `f32` | absent | Repetition penalty, `(0.0, 2.0]` (`1.0` = no-op). Omitted when unset. |
| `filter_prompt` | `String` | — | **Required for the filter to be active.** System/instruction prompt sent to the filter model. Blank or absent → filter is inert. |
| `inline_prompt` | `String` | — | Read only with `output_filter = "inline"`: the instruction appended to the reply model's system prompt. Blank or absent → inline softening is inert. See [below](#inline--softening-by-the-reply-model). |
| `trigger` | inline table | absent (every turn) | AND-gate on when to apply the filter. Omit the whole key to filter every qualifying turn. |
| `timing` | `"after_extract"` \| `"before_extract"` | `"after_extract"` | Controls whether the tasks after the reply read the original or the filtered text (see below). |

Per-tier sub-tables (`[tasks.chat_output_filter.tiers.<tier>]`) may override
`model`, `fallback`, `retry_depth`, `filter_prompt`, `inline_prompt`, `trigger`, and `timing`; a
tier that omits one falls back to the default `[tasks.chat_output_filter]` block.
**`temperature`, `max_tokens`, and the four sampling knobs are task-level only**
(per-tier sub-tables do not override them — the same rule as every other task).

#### `trigger` predicates

`trigger` is an optional inline table. Every predicate you include must pass; predicates you omit are treated as passing. Omit `trigger` entirely to filter every qualifying turn.

| Predicate | Type | Semantics |
|---|---|---|
| `random` | `f64` in `(0.0, 1.0]` | Probability that this turn passes. `random = 0.3` → ~30 % of turns are filtered. Unlike `input_filter`, this range is **not validated at boot**: the per-turn draw is uniform in `[0.0, 1.0)`, so `random ≥ 1.0` always fires and `random ≤ 0.0` never fires — no load-time or runtime error either way. |
| `models` | `Array<String>` | Turn passes only if the producing model id is in the list. |
| `traits` | `{ any = [...], when = "present" \| "absent" }` | Turn passes only if at least one tag in `any` is present (`when = "present"`) or absent (`when = "absent"`) among the tags **actually injected** into the prompt — i.e. after tier `allow_traits` gating, the same set reported in the `final` frame's `prompt_injected`. A trait the tier dropped does not count as present. |

#### `timing` and extract behavior

| `timing` | The tasks after the reply read | Notes |
|---|---|---|
| `"after_extract"` *(default)* | Original (pre-filter) text | The affinity evaluation, the scene secretary and the reaction see the unmodified reply; only the rewritten text is delivered to the client and persisted in `chat_messages`. |
| `"before_extract"` | Filtered text | Those tasks read the rewritten text too. Use this when the filter normalizes content that they should reflect. |

The relationship scan reads the stored rows, so memory is always extracted from
the filtered text, whatever `timing` says.

#### Delivery

The filtered reply streams to the client incrementally, not as one block
delivered at the end. The engine holds the filter model's output back until
it has 120 characters (or the stream ends, if sooner), checks that head for a
refusal exactly as it would for a complete response, and only then starts
emitting `delta` frames — so nothing reaches the client before that check
passes. If an attempt fails after it has already started streaming, the turn
supersedes that partial bubble with a fresh one from the next attempt (or the
fail-open original) instead of continuing it — see the SSE frame sequence in
[api-reference.md](api-reference.md#post-compchatsession_idmessagestream). The
holdback and any superseded text are internal; a client's user-facing
experience does not distinguish a filtered turn from an ordinary streamed
reply.

**Fail-open:** each model in the chain gets `timeout_secs` (default 15). An attempt that times out, errors, or fails the validity gate — an empty reply, `finish_reason = content_filter`, a refusal phrase in its first 120 characters, or under 80 characters in all — walks to the next model; when the chain runs out the engine delivers the **original** reply unchanged (the filter never blocks the chat response). A reply shorter than 80 characters therefore always comes through unfiltered.

#### What is stored / shown

Only the **filtered** text is written to `chat_messages` and shown to the client. The original text is read by the tasks after the reply when `timing = "after_extract"` (default) and is then discarded. History replay therefore shows the filtered version.

#### `"inline"` — softening by the reply model

With `output_filter = "inline"` no second model runs. The reply model softens its own reply: on
a turn the trigger passes, `inline_prompt` is appended to its system prompt as the last
paragraph, verbatim, and the reply streams as any reply does.

```toml
[tasks.chat_companion.tiers.free]
output_filter = "inline"

[tasks.chat_output_filter]
inline_prompt = "Keep this reply suggestive rather than explicit."
trigger = { traits = { any = ["nsfw_boost"], when = "absent" } }
```

- It is live when `[tasks.chat_output_filter]` exists and the resolved `inline_prompt` (the tier
  block, then the task block) is non-blank. Otherwise it is inert.
- `trigger` is the key the rewriting filter reads. `random` is drawn once per turn and `traits`
  reads the tags actually injected. `models` is read against each model the reply chain tries,
  so a fallback the list does not name sends the prompt without the instruction.
- `model`, `fallback`, `retry_depth`, `timing`, `filter_prompt` and the sampling keys are not
  read. A block that holds only `inline_prompt` and `trigger` is valid. `filter_prompt` and
  `inline_prompt` may sit in one block: the switch picks which is read, so moving a tier from
  one way to the other is one value.
- A tier runs one of the two, never both. `output_regex` applies as on any reply.
- The reply's row records it. `metadata.inline_filter` holds the trigger's predicates that
  fired, as `filter_triggers` does for the rewriting filter, and `{}` for a trigger with no
  predicate. `filter_model`, `pre_filter_content` and `filter_triggers` are not written, and
  `final.filtered` stays `false`: the client received the model's own output. A hop that failed
  after its bubble opened leaves an empty row of its own, with the key when the instruction was
  in that hop's prompt.
- A group turn softens the same way, speaker by speaker.

#### SSE `final`-frame fields

The `final` event emitted at the end of a chat SSE stream includes several new
fields. These are independent of whether the filter ran — all are always present
when the frame is emitted.

| Field | Type | Notes |
|---|---|---|
| `filtered` | `bool` | `true` if the client received non-raw output this turn — set by the regex strip (`output_regex`), the rewriting `output_filter`, or both; `false` otherwise. Inline softening does not set it. |
| `retries_chat` | `u32` | Number of fallback retries consumed by the chat model call (0 = primary succeeded). |
| `retries_filter` | `u32` | Number of fallback retries consumed by the filter model call (0 = primary succeeded or filter did not run). |
| `prompt_injected` | `Array<String>` \| `null` | Trait tags that were injected into the prompt this turn, or `null` if none. Independent of the filter. |
| `tier` | `String` \| `null` | Echo of the `tier` field from the request, or `null` if none was sent. Independent of the filter. |

### `output_regex` — deterministic per-model regex strip (chat task only)

`output_regex` is an array of strip rules on `[tasks.chat_companion]` (task-level
only — no per-tier override). Each rule deletes or replaces regex matches in the
assistant reply produced by any model in `models`. It is **off by default** (absent
or empty array means no stripping).

```toml
[tasks.chat_companion]
output_regex = [
  # Strip a model's self-narrated photo line on reply_text_image turns.
  { models = ["thedrummer/cydonia-24b-v4.1"],
    pattern = '\s*\[你给对方发送了一张照片[：:][^\]]*\]\s*$' },
  # Replace matches instead of deleting (replacement defaults to "" = delete):
  # { models = ["x/y"], pattern = '...', replacement = "…" },
]
```

#### Rule shape

| Field | Type | Required | Notes |
|---|---|---|---|
| `models` | `Array<String>` | yes | Model ids whose replies this rule applies to. Exact string match against the chat model id that produced the reply — i.e. the row's `model` column, NOT `filter_model` (which is set to `"<regex>"` when a strip fires). |
| `pattern` | `String` | yes | Rust `regex` crate pattern. **No lookaround or backreferences** — anchor with `$`, `^`, `\s*`, char classes. An invalid pattern causes server boot to fail. |
| `replacement` | `String` | no | Text to substitute for each match. Absent or `""` = delete the match. |

Rules are checked in declaration order; all matching rules are applied sequentially
to the same reply.

#### Execution order — layer 0

The regex strip runs **before** any other processing:

1. Regex strip (layer 0) — applied first, before the client sees anything
2. LLM `output_filter` (if enabled) — second pass
3. Memory and affinity — read the already-stripped text

The matched text therefore reaches **neither** the client **nor** the stored
`content` **nor** memory and affinity — regardless of `timing` on
`[tasks.chat_output_filter]`.

#### Audit columns

| Column | Value when strip fires |
|---|---|
| `pre_filter_content` | The raw (pre-strip) reply |
| `filter_model` | `"<regex>"` |

These columns are set only when at least one rule actually changes the reply (same
as the LLM filter — a no-op strip leaves them null).

#### Artifact-only reply ⇒ empty bubble

When the reply is **entirely** an artifact (e.g. a bare
`[你给对方发送了一张照片：…]` with nothing else), the strip empties it. There is
**no fail-safe**: the client receives **no content bubble** (no delta is sent),
the row persists empty `content` (`""`), and the audit columns are still set
(`pre_filter_content` = the raw reply, `filter_model` = `"<regex>"`). The
downstream client decides how to render an empty/NULL reply — the reference web
client simply doesn't show it, which reads as a ghost-like non-reply and tends
to make the user follow up (closer to chatting with a real person).

#### `filtered` flag

The SSE `final`-frame `filtered` field is `true` when the client received non-raw
output from **either** the regex strip **or** the LLM `output_filter` (or both).

A BYOK hop applies the `output_regex` rules of its request's `byok` block
instead of these (see [byok.md](byok.md)); these rules apply to the
deployment's own hops.

### `input_filter` — user-input rewrite (chat task only)

`input_filter` is a trigger on `[tasks.chat_companion]` (default `false`,
task-level only — no per-tier override). It accepts a **bool or a probability**:
`false` = off, `true` = every turn (= `1.0`), `0.8` = a per-turn coin flip that
fires on ~80% of turns. A number outside `[0.0, 1.0]` (or non-finite) is rejected
at config-load time. When it fires for a user **Reply** turn, that turn is passed
to a second LLM (`[tasks.chat_input_filter]`) BEFORE generation. The filter
returns a JSON verdict:

- `{"rewrite": false}` — the input is meaningful; the engine uses it verbatim.
- `{"rewrite": true, "content": "…", "reason": "…"}` — the input was meaningless
  (e.g. `1111`, `？？？`, key-mashing); the engine uses `content` instead.

The user's **original** text is always persisted as `content` and shown to the
client. A rewrite is stored in `pre_filter_content` (model-facing only),
`filter_model`, `f_generation_id`, and `filter_triggers = {"reason": …}`. The
model and memory recall see the effective text (`pre_filter_content ?? content`)
for user rows; the views reader, memory and affinity keep reading the original.

The filter runs only when `input_filter` fires (`true`, or the per-turn draw
passes its probability) AND `[tasks.chat_input_filter]` exists with a non-blank
`filter_prompt`. It is **fail-open**: any error, timeout, unparseable verdict, or
refusal leaves the original input untouched. A turn that carries a user action
with blank `content` skips the filter — there is nothing to rewrite. Pick a
fast, cheap model — at `input_filter = true` it runs on every user turn before
generation.

#### `[tasks.chat_input_filter]` fields

Reuses the standard task shape: `model`, `fallback`, `retry_depth` (default 1),
`temperature`, `max_tokens`, `filter_prompt`. `trigger`, `timing` and `allow_traits` are ignored (the input
filter has no triggers or timing); a `tiers` block refuses to boot, since tier
blocks are limited to `chat_companion` and `chat_output_filter`.

### `tones` — chat tones (chat task only)

`tones` on `[tasks.chat_companion]` turns on the engine's chat tones. It is
task-level only, with no per-tier override. It has five keys, `emotional`,
`focused`, `erotic`, `mean` and `drowsy`; each is off when absent or `0`, and
each works without the others. With all five off (the default) every prompt,
request and stored row is what it is without the table. A value outside
`[0.0, 1.0]`, or a tone name other than those five, refuses to boot.

```toml
[tasks.chat_companion]
tones = { emotional = 0.05, focused = 1.0, erotic = 1.0, mean = 1.0, drowsy = 1.0 }
```

The judge never picks the tone, and iron rule ① of a 1:1 reply keeps its default
wording. The engine decides the tone on the turn's final plan, and
only a reply that bears text has one. When more than one tone could apply,
`mean` wins over `drowsy`, `drowsy` over `erotic`, `erotic` over `emotional`,
and `emotional` over `focused`: the first roll to win names the message, and no
later roll is made.

- **A 1:1 text turn without a user action** is `emotional` with probability
  `min(1, emotional × temperament × needs × compatible)`:

  | factor | value |
  |---|---|
  | `temperament` | the persona's `art_metadata.moody` and `art_metadata.sentimental`: ×3 when either is `true`, not ×9 when both are; `moody: false` ×⅓, or ×1 beside `sentimental: true`; neither ×1. `moody` also weighs the thirteen conflict life events ([life-events-needs.md](life-events-needs.md#conflict-by-target)) |
  | `needs` | ×3 when she badly wants to be cared about (`emotional` high), is craving (`indulgence` high), or is anxious, low or afraid (`anxiety`, `dejection` or `fear` high); any one of them, not stacking; without the judge she has no such state ×1 ([her needs and feelings](#her-needs-and-feelings)) |
  | `compatible` | ×2 when the turn's `affinity_scope` has a chemistry axis |

  With `emotional = 0.05`, a compatible pair and one of those five give 0.30,
  and a `moody` or `sentimental` persona then 0.90.
- **A 1:1 text turn without a user action that did not come up `emotional`**
  is `focused` with a probability that follows what she is doing:

  | the turn | p |
  |---|---|
  | she is at work: the incident under way is `temp_work`, or the background is `business_trip` and no incident is under way | `focused` |
  | off work, no incident under way, any background: the persona's `art_metadata.employed` is `"full_time"` and `art_metadata.avoidant` is `true` | 1/4, for any value of `focused` above 0 |
  | the same, with only one of the two | 1/8, for any value of `focused` above 0 |
  | any other | no roll |

  `focused = 1.0` makes every such turn at work `focused`; the key switches
  the two chances off work on and does not scale them. See
  [life-events-needs.md](life-events-needs.md#at-work).
- **A 1:1 turn carrying one of twenty-three user actions** (`french_kiss`, `tease`,
  `hug_from_behind`, `touch`, `strip`, `ask_strip`, the naturism and passion together actions
  `shower_together`, `bath_together`, `body_wash_together`, `hot_tub_together`, `free_dive_together`,
  `ride_horse_naked_together`, `yoga_naked_together`, `hike_naked_together`,
  `hot_spring_naked_together`, `dance_naked_together`, `massage_naked_together`, `catch_fish_naked_together`
  and `sex_together`, and `propose`, `break_up`, `threaten`, `tip`), or an
  `ask_wear` of `underwear`, `towel`, `leaves`, `leaf`, `foam`, `naked_apron`, `lingerie` or `sexy_pajamas`, is always
  `emotional`, accepted or refused, while `emotional` is above 0. Any other
  action turn is never `emotional`, and no action turn is ever `focused`.
- **The message a life event sends when it starts** is `emotional` for twenty-four
  kinds while `emotional` is above 0 ([life-events-needs.md](life-events-needs.md#how-she-tells-it)).
- **Her ask for sex [out of temper](life-events-needs.md#out-of-temper)** and her
  reply to either answer are always `emotional` while `emotional` is above 0,
  and never `erotic`.
- **Four moments** are `erotic` with probability `erotic`, one roll each:

  | the moment | the message | when the roll is lost |
  |---|---|---|
  | a passion-group action of the user's (`sex_together`, `body_wash_together`, `hot_tub_together`), accepted | her reply on that turn | `emotional` as above, else the default reply |
  | a gesture with the [passion attribute](life-events-needs.md#the-passion-attribute) (`french_kiss`, `tease`, `lick`, `touch`, `ask_massage`), accepted | her reply on that turn | `emotional` as above for `french_kiss`, `tease` and `touch`, else the default reply |
  | her `sleep_together`, `bathe_together`, `body_wash_together` or `hot_tub_together` ask, accepted by the user (a `sleep_together` asked out of temper excepted) | her reply to the answer | the default reply |
  | `sudden_desire`, told as an event and not as [an ask in its place](life-events-needs.md#out-of-temper) | the message the event sends when it starts | `emotional` as above, else the default message |

  One message each: the turns that follow draw as any turn does. A refused
  passion-group action or passion gesture, her ask itself, her reply to a decline and
  `fall_asleep_together` are not among them. `erotic = 1.0` makes every such
  moment `erotic`.
- **A 1:1 text turn without a user action** is `erotic` 1 time in 8, for any
  value of `erotic` above 0, when the persona's `art_metadata.sex_addict` is
  `true` (in `eros_first`, when it is not `false`), the pair's chemistry tier is 3 or above, and no incident is under
  way, or the one under way is `sudden_desire`, `strip`, `streaking`,
  `just_have_sex`, `masturbating`, or a naturism- or passion-group kind. [The
  cooldown of a together action](life-events-needs.md#the-cooldown-of-a-together-action)
  counts here, for `focused` and for `drowsy` as an incident of its kind. This
  roll comes before the `emotional` draw. The key switches the 1/8 on and does
  not scale it.
- **A 1:1 text turn without a user action** is `mean` with probability `mean`
  when it has a cause, the first of these that holds:

  | cause | when |
  |---|---|
  | a cold war | the session's [cold war](affinity-model.md#the-cold-war) is on |
  | on edge, and short of patience with the user | her `irritability` is `high`, and `patience` is in the turn's `affinity_scope` and under 0.35: the reading that puts the impatient directive in `[mood]` |
  | on edge, and moody | her `irritability` is `high` and the persona's `art_metadata.moody` is `true` |

  Her `irritability` alone draws nothing: `mean` is aimed at the user. It is
  read from her state after the turn's message, which only a deployment with
  the judge has ([her needs and feelings](#her-needs-and-feelings)). This
  roll comes first. `mean = 1.0` makes every such turn `mean`. The turn that
  starts a cold war is not one (the flag is set after its reply), nor is the
  message that announces it. A date's turns read the inviting session's
  cold war and roll the same way. Her replies are part of what the judge
  reads, so a cold war may last longer with the tone on: the way out is three
  judged turns above the lowest patience level, and a deployment that finds
  cold wars too long lowers the key.
- **A 1:1 text turn without a user action** is `drowsy` with probability
  `drowsy` when she just woke beside the user: the newest `asleep_together` or
  `having_sex_together` event the session placed has ended, no more than 12
  hours ago, she has written no line with text in the session since, and no
  incident is under way. This roll comes after `mean` and before the others.
  Whatever her first line after the event is (a reply to an action, a
  proactive message, a reply whose roll was lost) uses the moment up. An
  event cut short counts as one that ended. There is no romance condition and
  no chemistry floor. A message that wakes her from her own night's sleep
  draws no tone ([life-events-needs.md](life-events-needs.md#sleep)).

Every `erotic` message, at a moment or drawn, also needs all of these; when one
fails no `erotic` roll is made and the message is what it would be without the
key:

- the message's `affinity_scope` has a chemistry axis (her reply to an answer
  reads the scope the answer request carries);
- no cold war is on;
- a persona whose `art_metadata.is_virgin` is `true` is at chemistry tier 4 or
  above. This reads the card alone and does not lapse once she has had sex: the
  life-event draw reads `is_virgin` as a fact that ends with her first time, the
  tone reads it as character.

Group turns, `/open`, every proactive message other than the two named above,
edit and image-edit turns and voice calls never take a tone.

**An `emotional` reply** is written from the persona and what the user just said
or did, with little else in front of the model:

- The request is the system prompt and one user message: the turn's own line
  (with its image preamble and action marker), or the event's cue. No earlier
  row of the session is sent.
- The system prompt leaves out `[user_profile]`, the affinity conclusions
  (`[relationship]`, `[mood]`, `[feelings]`),
  `[emotional_context]`, `[reactions]` and the anniversary line, and no
  per-turn nudge is rolled. `[reply_length]` is fixed at its lowest tier
  (最多 1 句，不超过 40 字; a matching [style](#styles) drops the sentence
  ceiling). With `[mood]` go the lines her feelings add to
  it ([her needs and feelings](#her-needs-and-feelings)).
- It keeps the persona blocks, prompt traits, `[character_state]` (outfit,
  lingering effects, needs), `[now]` with her events, `[quote]`, `[user_action]`
  on an action turn, `[limits]`, and iron rule ①.
  `[world_memories]` and `[world_stories]` render from their digests only:
  no embedding call is made.
- `[relationship_memories]` holds the relationship's three latest episodes and
  nothing else; none when the turn's `memory_scope` turns the private layer
  off. The user's views, in `[user_profile]`, and the shared layer but for
  `[limits]` stay out.

**An `erotic` reply** is an `emotional` reply with two additions. Everything
above holds for it: no history, no profile, the same blocks kept and left out,
the three episodes, the lowest `[reply_length]`.

- `[relationship]` is rendered as the default prompt renders it, from the
  message's affinity and scope: who the user is to her.
- `[this_turn]` holds one line, set by the pair's chemistry tier:

  | chemistry tier | the line |
  |---|---|
  | 3 and below | `- 你此刻对对方有欲望：话里带着撩拨和暗示，慢一点，贴近一点` |
  | 4 | `- 你现在很想要对方：语气放软、放慢，带着勾人的意味` |
  | 5 | `- 你的心思和身体都在对方身上：说话带着诱惑，不必遮掩` |

  The everyday draw starts at tier 3 and a virgin persona at tier 4; a moment
  has no floor of its own, so a pair below tier 3 reads the first line.

Her reply to an accepted ask is built the same way: the system prompt and the
answer's cue as the one user message.

**A `drowsy` reply** is built as an `erotic` reply is, with another line: no
history, no profile, `[relationship]` rendered, the lowest `[reply_length]`.
`[this_turn]` holds one line, set by the pair's chemistry tier; the line also
says that they just woke side by side, since nothing else in the prompt does:

| chemistry tier | the line |
|---|---|
| 1–2 | `- 你们一起睡了一觉，你刚醒，脑子还没转起来：说得含糊简短，想到什么说什么` |
| 3 | `- 你刚在对方身边睡醒，人还迷糊：话少、慢半拍，带着没睡够的黏糊` |
| 4–5 | `- 你刚醒，还赖在对方身边不想动：声音懒懒的，回得短，带一点撒娇` |

**A `focused` reply** is written like someone with work in hand: the default
request and system prompt, with these differences:

- The system prompt leaves out `[feelings]` and `[emotional_context]`.
  `[reply_length]` is fixed at its lowest tier (最多 1 句，不超过 40 字),
  whatever the affinity or the mode; a matching [style](#styles) drops the
  sentence ceiling.
- No per-turn nudge is rolled. `[this_turn]` holds one line, the same at work
  and off work:
  `- 你手上有工作，心思在工作上：回得简短利落，先顾手上的事`.
- Everything else is the default's: the chat history, `[user_profile]`,
  `[relationship_memories]`, `[world_memories]`, `[world_stories]`,
  `[character_state]`, `[relationship]`, `[mood]`, `[quote]`,
  `[now]`, the iron rules, `[output]`,
  `[limits]` and `[reactions]`.

**A `mean` reply** is built as a `focused` reply is, with another line: the
history, the profile, the memories and `[relationship]` (which says the cold
war is on, when one is) are kept, `[feelings]` and `[emotional_context]` are
left out, `[reply_length]` is at its lowest tier and no nudge is rolled.
`[mood]` leaves out the line of her `irritability`, which says her temper is
not aimed at the user. `[this_turn]` holds one line, set by the turn's cause.
In a cold war it follows the pair's bond tier, and the closer the pair, the
less she explains:

| bond tier | the line |
|---|---|
| 1–2 | `- 你还在生对方的气：话里带刺，回得冷淡简短，不主动缓和` |
| 3 | `- 你们在冷战，你不想好好说话：挑对方话里的毛病，冷言冷语，一句带过` |
| 4–5 | `- 你心里憋着火：说话刻薄，不留情面，也不解释自己为什么生气` |

Outside a cold war the line is the same at every bond tier:

| cause | the line |
|---|---|
| on edge, and short of patience with the user | `- 你本来就对对方没什么耐心，现在又正烦着：话里带刺，回得冷淡简短` |
| on edge, and moody | `- 你烦得很，谁来都没好脸色，对方也一样：话里带刺，回得短` |

Post-processing (memory, affinity, views) runs as on any turn, and the model,
sampling, output filter and frames are those of the chat task.

**The record.** Every assistant row of a message for which a roll was made carries
`metadata.tone`: the final tone, `"mean"`, `"drowsy"`, `"erotic"`, `"emotional"`,
`"focused"` or `"default"`. A turn whose `mean` or `drowsy` roll was lost, and
no later roll won, carries `"default"`.
Her reply to an accepted ask that lost its `erotic` roll carries `"default"`. While
`emotional` is above 0, the rows of a listed action turn and of a listed
event message carry `"emotional"` too; the user row's `metadata.action` and the
message's `metadata.proactive` tell those apart from a drawn turn. With
`focused` alone, a listed action turn makes no draw and its rows carry no `tone`. A turn the
tone did not touch has no `tone` key. The tone is stored nowhere else: not on
the judge's decision row and not in any frame.

#### Styles

`styles` on `[tasks.chat_companion]` holds lines of the deployment's own for a
reply's system prompt, chosen by the reply's tone. The engine ships no text of
its own; the example configuration carries one commented entry.

```toml
[tasks.chat_companion]
styles = [
  { tones = ["default", "emotional"], text = "这是手机上的文字聊天：想到什么发什么，拆成一到三条短消息，每条之间空一行，句尾不必加句号。" },
]
```

| Key | Required | Notes |
|---|---|---|
| `text` | yes | The line, appended as written with the whitespace around it trimmed. A line break inside is allowed. Blank refuses to boot. |
| `tones` | no | The tones the line is for: `default`, `emotional`, `focused`, `erotic`, `mean`, `drowsy`. Omitted means every tone. An empty list or an unknown name refuses to boot. |

An unknown key in an entry fails the parse. There is no per-tier form.

- **Where the lines go.** The entries that match the reply's tone are appended in
  configuration order, each on its own line, directly after `[output]` and before
  `[limits]`.
- **`[reply_length]`.** While an entry matches, the block keeps its character
  ceiling and drops its sentence ceiling: `最多 2 句，不超过 80 字` becomes
  `不超过 80 字`. A style may then ask for several short messages.
- **Beside a card's `length` text.** A card's
  [phase](eros-character/eros-character-v2.0.md#where-a-beats-text-goes) can
  place a line of its author's at the same position. On a turn that has both,
  the deployment's lines come first and the card's line after them, and the
  `[reply_length]` block is left out whole.
- **Reach.** Every 1:1 text message written in a tone: a reply, `/open`, an event
  message, her answer to a life choice, the text beside a picture. A message for
  which no roll was made is `default`. Voice and group seats are never styled.

### `history_rows` — the reply's history (chat task only)

`history_rows` on `[tasks.chat_companion]` is the size of the window of chat
history a reply reads, the turn's own row included. The default is `3`, the legal
range `1..=60`; a value outside refuses to boot. It is task-level only, and
nothing else sizes the window: a new relationship gets the same rows as an old
one.

```toml
[tasks.chat_companion]
history_rows = 3
```

Three things are kept whatever the number is, as far as the rows were fetched:

- the turn's own row;
- the previous exchange, which is the user's last message before this one and
  every row after it;
- at least two rows before the turn's own.

The rows sent can therefore differ from the number:

- **More.** `1` and `2` behave as `3`. At the default, a previous exchange of
  three rows (a message answered with a text row and a picture row) sends four.
- **Fewer.** The engine takes the leading sentence off an assistant row before it
  is sent, and drops a row that had nothing else. It fetches
  `max(history_rows, 20)` rows, so below `20` a spare row takes the place of a
  dropped one; from `20` up there is none.

Async messages [answered together](api-reference.md#post-v2compsessionsession_idmessageasync)
take one row, on that turn and on every later one. A reply stands right after the
message it answers, also when it was stored after a later message.

| Reply | History |
|---|---|
| `emotional`, `erotic`, `drowsy` | None ([tones](#tones--chat-tones-chat-task-only)) |
| A group seat | Its own window of twenty rows |
| Any other, with `CHAT_NOISE_CANCELLATION_DISABLED` set | The twenty newest rows whole, whatever `history_rows` says |

### Deadlines

`timeout_secs` is read on every LLM task, in seconds. The range is `1..=3600`;
anything else refuses to boot. What one deadline covers differs by task:

| Task | Default | Covers |
|---|---|---|
| `pde_decision` | 15 | Each attempt, opening included |
| `pde_scene` | 15 | The whole chain |
| `pde_wardrobe`, `chat_reaction`, `chat_output_filter`, `chat_input_filter`, `chat_vision`, `chat_image_prompt_compose`, `chat_image_edit_compose`, `world_post_image` | 15 | Each attempt |
| `scene_extraction` | 30 | Each attempt |
| `affinity_evaluation`, `affinity_summary` | 30 | The call, fallbacks included |
| `activity_judge` | 45 | The call, fallbacks included |
| `event_script` | 60 | The call, fallbacks included |
| `chat_companion` | 120 | A streamed attempt after it opened. A reply that is not streamed (a proactive message without a stream, the text half of an edited picture) as a whole call |
| `chat_voice`, `chat_speech` | 120 | A streamed attempt after it opened |
| `group_director` | 120 | Each attempt, with `open_timeout_secs` on top |
| `dreaming_scan`, `arc_rewrite`, `view_extraction`, `auto_bio`, `turn_signal` | 120 | The call, fallbacks included |
| `chat_video_prompt_compose` | 120 | Each attempt |
| `world_director`, `world_stories_director` | 100 | Each of up to two calls |
| `world_post` | 300 | Each of up to two calls |
| `world_comment`, `world_reply` | 300 | The call, fallbacks included |

A task that borrows another block's model keeps its own deadline: with no block of
their own, `chat_image_edit_compose` stays at 15 and `activity_judge` at 45,
whatever `timeout_secs` the block they borrow from sets.

Two more keys are waits, with the same range:

| Key | Default | The wait |
|---|---|---|
| `[tasks.chat_companion].open_timeout_secs` | 20 | For any streamed reply to open: chat, voice, speech, a proactive message and the group director |
| `[tasks.pde_wardrobe].wait_secs` | 2 | Of a text reply for the wardrobe steward's answer |

**A deadline has to fit the claim its job runs under.** Some tasks run on a claim
that another worker may take over once it is old. The engine refuses to boot on a
`timeout_secs` that would let the call outlive its claim, and names the largest
value it accepts. The defaults always pass.

| Task | Largest `timeout_secs` accepted |
|---|---|
| `dreaming_scan`, `arc_rewrite` | `DREAMING_CLAIM_STALE_SECS` − 1 (599 at the default 600) |
| `view_extraction` | 539 |
| `activity_judge` | 119 |
| `world_director`, `world_stories_director` | 899 |

The dreaming sweeper claims up to ten relationships at once and refreshes each
claim at its turn, so a claim still waiting in a batch can age out while the scans
before it run long.

**Deadlines and reasoning.** Leave reasoning on for a model that is meant to
reason, and make room for it:

- size `max_tokens` for the reasoning tokens as well as the answer, since both
  count against it;
- raise the deadline before the reasoning level;
- a chat turn as a whole is bounded by `CHAT_QUEUE_GEN_TIMEOUT_SECS` (default 300),
  which has to hold the judge and the reply together.

The example configuration keeps reasoning off for every task but
`group_director`, and carries a commented rule that turns it on for replies in the
`default` and `focused` tones.

## Task names

| Name | Consumed by | Status |
|---|---|---|
| `chat_companion` | `pipeline::handlers` via `resolve()` (chat completions) | live |
| `chat_output_filter` | `pipeline::stream` via `resolve_output_filter()` (optional second-pass rewrite of the chat reply before delivery) | live |
| `pde_decision` | `pipeline::stream`, from `run_stream_with` (the judge before the reply: `run_ruling`, which asks one question on a turn that has one. The judge is off when `filter_prompt` is absent or blank; `ghosting` and `ghost_chance` are read either way. See [below](#taskspde_decision--opt-in-llm-pde-judge)) | live (opt-in) |
| `turn_signal` | `pipeline::signal::label`, from `pipeline::post_process::run_with` via `resolve_turn_signal()` (one label on the user's message after a 1:1 chat turn she answered, applied to her stored state; read with a judge prompt set, off when the task block is absent or its `filter_prompt` blank. See [below](#tasksturn_signal--the-label-on-the-users-message-opt-in)) | live (opt-in) |
| `pde_wardrobe` | `pipeline::wardrobe::dress`, from `pipeline::stream::build_delegated_image_prompt_for` and, ahead of the reply of a 1:1 turn that answers with text and a picture, from `pipeline::stream::run_stream_with`, via `resolve_wardrobe()` (the wardrobe steward: what she wears in a chat-pipeline picture nothing else has dressed — a 1:1 turn's, a group turn's, an event message's; off when the task block is absent or its `filter_prompt` blank, and inert with a boot WARN without `[tasks.chat_image_prompt_compose]`. See [below](#taskspde_wardrobe--the-wardrobe-steward-opt-in)) | live (opt-in) |
| `pde_scene` | `pipeline::scene::direct`, started from `pipeline::stream::run_stream_with` via `resolve_scene_director()` (the scene director: where she is in a 1:1 chat turn outside a date, asked whether or not the judge is; its answer reaches that turn's reply prompt, composer and wardrobe steward; off when the task block is absent or its `filter_prompt` blank. See [below](#taskspde_scene--the-scene-director-opt-in)) | live (opt-in) |
| `scene_extraction` | `pipeline::scene::note`, from `pipeline::post_process::run_with` via `resolve_scene_secretary()` (the scene secretary: after a 1:1 chat turn outside a date, notes where she is now, for the next director; off when the task block is absent or its `filter_prompt` blank. See [below](#tasksscene_extraction--the-scene-secretary-opt-in)) | live (opt-in) |
| `event_script` | `pipeline::event_script::write`, detached, via `resolve_event_script()` (the event scriptwriter: writes one script for a life event when it starts; off without a group. See [below](#tasksevent_script--the-event-scriptwriter-opt-in)) | live (opt-in) |
| `chat_image_prompt_compose` | `pipeline::stream`, and `pipeline::proactive` for a life event's picture (image-prompt composer; **required for image turns** — the judge writes no seed, so without this task the engine reports 可发图=否 and downgrades image actions. Generates the prompt from turn context and returns JSON `{prompt, caption}`; `caption` is persisted to `metadata.image.caption` and is what history-facing renders read) | live (required for images) |
| `chat_image_edit_compose` | `routes::image_edit` via `resolve_image_edit_compose()` (image-EDIT composer for `POST /v2/comp/session/{session_id}/message/{message_id}/image/edit`; revises a picture the character already sent from an instruction. **Optional even for the endpoint** — with this block absent the endpoint runs on `[tasks.chat_image_prompt_compose]`'s chain and parameters with the engine's built-in edit prompt; with both blocks absent the endpoint answers 501) | live (optional) |
| `chat_video_prompt_compose` | `pipeline::video::run`, started from `routes::video_compose` via `resolve_video_prompt_compose()` (the video prompt composer for `POST /v2/comp/session/{session_id}/message/{message_id}/video/compose`: one short image-to-video instruction for a picture she sent, written from what the picture cannot show; needs a model that takes an image. `filter_prompt` is optional, a built-in prompt stands in; with the block absent both routes answer 501. See [below](#taskschat_video_prompt_compose--video-prompt-composer-opt-in)) | live (opt-in) |
| `chat_vision` | `pipeline::stream` via `resolve_vision()` (vision pre-stage: describes an `image_url` attachment into JSON before the reply prompt, or after the reply when the reply model is in `vision_models`; off when task block absent or `filter_prompt` blank) | live (opt-in) |
| `group_director` | `pipeline::group` via `resolve_group_director()` (the group chat director: one streamed call casts the speakers of a group turn; absent ⇒ the mentioned members and a few random others speak; a present section with a blank `filter_prompt` refuses to boot) | live (opt-in) |
| `affinity_evaluation` | `pipeline::post_process` (affinity verdict, one call per judged turn — two absolute 1..3 endpoint levels every time, plus the graded axes of each line whose [window](affinity-model.md#windows) closes on the turn, converted engine-side; runs after each Reply turn, fire-and-forget; **takes no `filter_prompt`** — the prompt is engine-owned and setting the key refuses to boot — **in any form, an explicit blank included**. Unlike every other task here, blank does not mean "off", so omit the key entirely. See issue #210) | live |
| `affinity_summary` | `pipeline::post_process::summarize_feeling` (rewrites `companion_affinity.feeling_clause` — the `[feelings]` block's first-person narrative — from band labels and recent judge reasons; runs after the affinity write, movement turns only (any nonzero judge grade, an endpoint level off baseline, or a refused action's tier drop; a ghost turn never reaches post-process) and only when the request actually injects an affinity axis; request-scoped and billed to the turn's user, not a sweeper. **Takes no `filter_prompt`** — the prompt is engine-owned, same policy as `affinity_evaluation`, and setting the key refuses to boot. Block absent ⇒ `feeling_clause` stays `NULL` and `[feelings]` never renders) | live (opt-in) |
| `chat_reaction` | `pipeline::reaction::react`, from `pipeline::post_process::run_with` via `resolve_reaction()` (her reaction to the user's message: after a 1:1 chat turn she answered the engine rolls a dice, `probability`, and on a hit one call picks an emoji or none, stored on the user's row; after a group turn each seated member rolls for herself, seven at most, `pipeline::reaction::react_in_group` from `pipeline::post_process::run_group`, each hit one call, stored in `engine.chat_message_reactions`; off when the task block is absent or its `filter_prompt` blank. See [below](#taskschat_reaction--she-reacts-to-the-users-message-opt-in)) | live (opt-in) |
| `activity_judge` | `pipeline::activity` via `resolve_activity_judge()` (settles a [date](activities.md): one call after the date ends returns the verdict on the whole date in the per-turn evaluator's ordinal shape, the date's episode and its journal moments. **Parameters-only, takes no `filter_prompt`** — the prompt is engine-owned, so setting the key refuses to boot, **in any shape, an explicit blank included** — same treatment as `affinity_evaluation`. Absent block ⇒ the judge resolves on `affinity_evaluation`'s model/budget (and on the global defaults only when that block is absent too); `max_tokens` is raised to at least 1200 either way. See [below](#tasksactivity_judge--the-dates-judge)) | live |
| `auto_bio` | `pipeline::auto_bio` via the generic `resolve()` (writes each user's [short bio](insights.md#the-bio) from their shared memories and views, from its own sweeper. Prompt-bearing; with the task block absent no bio is written. See [below](#tasksauto_bio--a-short-bio-of-the-user-opt-in)) | live (opt-in) |
| `view_extraction` | `pipeline::view_extraction` via `resolve_view_extraction()` (reads the user's own lines into their list of views, one run at a time per user: inline after a 1:1 text turn or a group turn, by the sweeper for idle users, and by `backfill-views`. Prompt-bearing, and every number of the reader is required beside the prompt. This block is the switch of views — with the task block absent nothing is read and no view enters a prompt. See [below](#tasksview_extraction--views-opt-in)) | live (opt-in) |
| `dreaming_scan` | `pipeline::dreaming::scan` via `resolve_dreaming_scan()` (the relationship scan: one call per stretch of a relationship's conversation returns memories of the user, an episode summary and journal moments; run inline at 20 pending turns, by the dreaming sweeper and by `backfill-dreaming`. Prompt-bearing, with `filter_prompt` required. This block is the scan's on/off switch — off when the task block is absent. The per-memory `domain` label the prompt emits decides which layer a memory is written to, and whether it is written at all. Contract: [below](#tasksdreaming_scan--relationship-scan-opt-in)) | live (opt-in) |
| `arc_rewrite` | `pipeline::dreaming::scan` via `resolve_arc_rewrite()` (folds every fourth episode into the relationship arc. **Parameters-only, takes no `filter_prompt`** — the prompt is engine-owned and the arc guard parses its reply, so setting the key refuses to boot, **in any shape, an explicit blank included**. Absent block ⇒ arc rewrites are skipped with one warning and episodes stay unfolded. See [below](#tasksarc_rewrite--relationship-arc-rewrite)) | live (opt-in) |
| `memory_extraction`, `insight_extraction`, `profile_rebuild`, `user_insight_extraction`, `user_insight_structuring`, `character_insight_extraction`, `character_insight_structuring`, `chat_product_qa` | nothing — retired. A present block is ignored with one boot warning, and a body rule that names one warns as an unknown task | retired |
| `chat_input_filter` | `pipeline::stream` (user-input rewrite filter; activated by `input_filter` on `[tasks.chat_companion]` and this task block; off by default) | live (opt-in) |
| `chat_voice` | `pipeline::voice::run_voice_turn`, reached from `routes::voice` (`POST /comp/voice/{session_id}/turn/stream`) via `resolve_voice()` (voice-channel companion reply; a blank `filter_prompt` does NOT disable it — falls back to the built-in directive; off when the task block is absent) | live (opt-in) |
| `chat_speech` | `pipeline::speech::run_speech`, reached from `routes::speech` (`POST /comp/chat/{session_id}/messages/speech`) via `resolve_speech()` (speech markup of her stored chat messages for a TTS model; a blank `filter_prompt` falls back to the built-in base directive; off when the task block is absent) | live (opt-in) |
| `world_director` | `pipeline::world::sweeper` via `resolve_world_director()` (background per-owner world-state director round; off when the task block is absent/blank, `WORLD_DISABLED` is set, or `WORLD_TICK_SECS=0`) | live (opt-in) |
| `world_stories_director` | `pipeline::story::sweeper` via `resolve_world_stories_director()` (per-persona story round in a loop of its own, gated on `world_director` also being configured; off when the task block is absent/blank, `WORLD_DISABLED` or `WORLD_STORIES_DISABLED` is set, or `WORLD_TICK_SECS=0`) | live (opt-in) |
| `world_post` | `pipeline::world_post::run`, after a stored round of `pipeline::world::sweeper`, via `resolve_world_post()` (the [town's posts](world-system.md#posts) in a call of their own; when the task block is absent the director writes them; never called for an owner with the town off or while `WORLD_TOWN_DISABLED` is set) | live (opt-in) |
| `world_post_image` | `routes::world_town` via `resolve_world_post_image()` (the prompt of a [town post's picture](world-system.md#pictures), composed the first time a client asks for it; the block's presence also lets the post writer flag posts, up to `max_per_round` a round; absent ⇒ no post is flagged and the route answers 409 for a post with no kept prompt. See [below](#tasksworld_post_image--a-town-posts-picture-opt-in)) | live (opt-in) |
| `world_comment` | `pipeline::world_town::sweeper` via `resolve_world_comment()` (hourly world-town comment round, gated on `world_director` also being configured — posts only exist downstream of it; off when the task block is absent/blank, `WORLD_DISABLED` or `WORLD_TOWN_DISABLED` is set, or `WORLD_TICK_SECS=0`) | live (opt-in) |
| `world_reply` | `pipeline::world_town::sweeper` via `resolve_world_reply()` (debounced/cooldown/capped responder reply to user comments on world-town posts, gated on `world_director` also being configured; off when the task block is absent/blank, `WORLD_DISABLED` or `WORLD_TOWN_DISABLED` is set, or `WORLD_TICK_SECS=0`) | live (opt-in) |
| `embedding` | `EmbeddingRouter::from_config()` at boot (`main.rs`), via `ModelConfig::resolve_embedding()` — routes `embed_query`/`embed_document`/`embed_documents` to native Voyage, the built-in OpenRouter embeddings endpoint, or a custom `[providers]` entry; absent block = native Voyage `voyage-4-lite` | live |

A `[tasks.<name>]` entry is only meaningful if the engine actually calls `model_config.resolve("<name>", ...)` somewhere. The current call sites are:

- `crates/eros-engine-server/src/pipeline/group.rs` → `group_director` via `resolve_group_director()` (group chat director, opt-in); `chat_output_filter` via `resolve_output_filter()` for each speaker
- `crates/eros-engine-server/src/pipeline/handlers.rs` → `chat_companion`
- `crates/eros-engine-server/src/pipeline/post_process.rs` → `affinity_evaluation`, `affinity_summary`; `scene_extraction` via `resolve_scene_secretary()` (the scene secretary, opt-in, 1:1 chat turns only); `chat_reaction` via `resolve_reaction()` (her reaction to the user's message, opt-in, 1:1 chat turns and group turns, resolved only on a turn that can carry one); `turn_signal` via `resolve_turn_signal()` (the label on the user's message, opt-in, 1:1 chat turns only)
- `crates/eros-engine-server/src/pipeline/stream.rs` → `pde_decision` via `resolve_pde()` (only when `filter_prompt` is set, on a turn that asks the judge something); `pde_scene` via `resolve_scene_director()` (the scene director, opt-in, resolved on every 1:1 chat turn outside a date); `chat_image_prompt_compose` via `resolve_image_prompt_compose()` (image-prompt composer, required for image turns, resolved lazily only on image turns); `pde_wardrobe` via `resolve_wardrobe()` inside `build_delegated_image_prompt_for` (the wardrobe steward, opt-in, resolved only for a picture nothing else has dressed); `chat_vision` via `resolve_vision()` (vision pre-stage, opt-in); `chat_input_filter` via `resolve_input_filter()` (input rewrite, opt-in); `chat_output_filter` via `resolve_output_filter()`
- `crates/eros-engine-server/src/pipeline/auto_bio.rs` → `auto_bio` (each user's short bio, opt-in; from its own sweeper)
- `crates/eros-engine-server/src/pipeline/view_extraction.rs` → `view_extraction` via `resolve_view_extraction()` (the views reader, opt-in; reached from post-process, from the views sweeper, and from the `backfill-views` subcommand)
- `crates/eros-engine-server/src/routes/voice.rs` → `chat_voice` via `resolve_voice()`
- `crates/eros-engine-server/src/routes/speech.rs` → `chat_speech` via `resolve_speech()`
- `crates/eros-engine-server/src/pipeline/world.rs`, `story.rs`, `world_post.rs`, `world_town.rs` → `world_director`, `world_stories_director`, `world_post`, `world_comment`, `world_reply` (the world sweepers, opt-in)
- `crates/eros-engine-server/src/routes/world_town.rs` → `world_post_image` via `resolve_world_post_image()` (the prompt of a town post's picture, opt-in, resolved only when a prompt is composed)
- `crates/eros-engine-server/src/pipeline/activity.rs` → `activity_judge` via `resolve_activity_judge()` (a date's settlement, from the end route, a send or `/open`)
- `crates/eros-engine-server/src/pipeline/dreaming/scan.rs` → `dreaming_scan` via `resolve_dreaming_scan()` and `arc_rewrite` via `resolve_arc_rewrite()` (the relationship scan and the arc rewrite it starts; reached from post-process at 20 pending turns, from the dreaming sweeper, and from the `backfill-dreaming` subcommand)
- `crates/eros-engine-server/src/pipeline/proactive.rs` → `chat_image_prompt_compose` via `build_delegated_image_prompt_for` (a `taking_selfie` event's picture, when the events request carries `image`; audit `source = event`)
- `crates/eros-engine-server/src/routes/image_edit.rs` → `chat_image_edit_compose` via `resolve_image_edit_compose()` (image-EDIT composer, resolved on every request to the edit endpoint; falls back to `[tasks.chat_image_prompt_compose]`'s chain when the edit block is absent — see below)
- `crates/eros-engine-server/src/routes/video_compose.rs` → `chat_video_prompt_compose` via `resolve_video_prompt_compose()` (the video prompt composer, opt-in, resolved once per job the start route accepts)

`embedding` doesn't go through the generic `resolve()` path above — it has
its own resolver, `ModelConfig::resolve_embedding()`, called once at boot
from `main.rs` to build the `EmbeddingRouter`. See "`[tasks.embedding]` —
active" below.

### `[tasks.chat_voice]` — voice-channel companion reply (opt-in)

Powers `POST /comp/voice/{session_id}/turn/stream`
(`pipeline::voice::run_voice_turn`, reached from `routes::voice` via
`resolve_voice()`). Off unless this task block exists.

- `model` — **must** be a single fixed, non-empty id. Unlike every other
  task, the round-robin array, the weighted table, and `tiers` all refuse to
  boot on `chat_voice` (mixing models mid-call isn't supported). `fallback`
  is still allowed as a sequential outage-retry chain.
- `filter_prompt` — optional voice directive override. Unlike
  `chat_vision`, a blank or absent value does **not**
  disable the feature — it falls back to the built-in directive (short,
  spoken, no markdown/emoji/bracketed stage directions).
- `tts_audio_tags` (bool, default `false`) — when `true`, the effective
  directive invites inline audio tags (`[laughs]`, `[whispers]`, …) that
  Gemini-family TTS models render as delivery cues. Tags pass through
  verbatim (streamed, persisted, replayed); the client must feed the text to
  a TTS model that understands them. Composes with a custom `filter_prompt`
  — the tag guidance is appended to it.
- `recall` (bool, default `true`) — per-turn read-only vector recall on the
  voice path. `false` keeps the voice prompt recall-free on every turn
  regardless of the request's `memory_scope` — config always wins over the
  per-request scope. See
  [memory-layers.md](memory-layers.md#voice-turns).

Call site: `crates/eros-engine-server/src/pipeline/voice.rs::run_voice_turn`.

### `[tasks.chat_speech]` — speech markup for chat messages (opt-in)

Powers `POST /comp/chat/{session_id}/messages/speech`
([api-reference.md](api-reference.md#post-compchatsession_idmessagesspeech);
`pipeline::speech::run_speech`, reached from `routes::speech` via
`resolve_speech()`). Off unless this task block exists. One call per message.

- `model` — **must** be a single fixed, non-empty id, as on `chat_voice`;
  the round-robin array, the weighted table and `tiers` refuse to boot.
  `fallback` is the sequential outage-retry chain.
- `filter_prompt` — optional override of the built-in base directive (prepare
  a line she already said for a text-to-speech voice; the context is not to be
  answered; reply with the line alone). A blank or absent value falls back to
  it. Whatever the base, the engine appends the mode sentence (words kept, or
  rephrased when the request says `rewrite`) and the audio-tag guidance, which
  lists the same tags as `chat_voice`'s `tts_audio_tags` and is used whether or
  not that key or that block is set.
- `max_tokens` — has to leave room for the source line plus its tags; too low
  a value comes back as `truncated` items. The shipped example uses 400.

The model's output is trimmed and returned as it is: no tag validation, no
output filter, no word-for-word check against the source.

Call site: `crates/eros-engine-server/src/pipeline/speech.rs::run_speech`.

### `[tasks.pde_decision]` — opt-in LLM PDE judge

The judge is a model call before the reply of a 1:1 chat turn. It is on when the block's `filter_prompt` is set. It answers one question, and only on a turn that has one: whether she accepts an action, or whether she attaches a picture to an ordinary turn.

Without a judge prompt, an action no rule or roll settled is accepted, no picture is attached to an ordinary turn, and silence on the score follows `ghost_chance`.

The reference prompt is in `examples/model_config.toml`. A judge prompt written for v3.2 or for `mode = "legacy"` has to be rewritten: see [the migration note](migrating/v3-4-legacy-judge-removed.md).

#### What the judge is asked

A 1:1 turn is decided in this order:

1. An offline life event of hers ghosts a text turn, unless [goodwill](affinity-model.md#goodwill) carries the turn past it ([ghost mechanics](ghost-mechanics.md#ghosting-the-engine-imposes)).
2. The user's row gets its read receipt (`read_at`): she has the message, whether or not she answers.
3. Low goodwill may leave a text turn unanswered ([ghost mechanics](ghost-mechanics.md#ghosting-on-goodwill)).
4. A text turn whose ghost score qualifies is rolled against `ghost_chance` (below).
5. The engine's rules and rolls settle the turn's action where they apply ([what a rule or a roll settles](#the-judges-context)).
6. The judge is asked, when there is something left to ask:

| The turn | The question |
|---|---|
| carries an action that no rule or roll settled | does she accept it or refuse it |
| carries no action, and a picture is possible and not forced | does she attach a picture |
| any other | none: no call is made |

A picture is possible when `[tasks.chat_image_prompt_compose]` is configured, whether or not the request carries an `image` block, so every ordinary turn waits for the judge. The block decides whether the picture is delivered: without it the turn is answered in text and flagged [`image_withheld`](api-reference.md#a-withheld-picture). A deployment that wants neither pictures nor the flag leaves the composer task out, and an ordinary turn then makes no judge call.

**The answer** is JSON with two keys, and only the key of the question asked is read:

```json
{"action_response": "accept", "picture": null}
{"action_response": null, "picture": {"alone": false, "image_ref": "face", "aspect_ratio": "3:4"}}
```

| Key | Value |
|---|---|
| `action_response` | `"accept"`, `"refuse"` or `null` |
| `picture` | `null` for no picture, or an object |
| `picture.alone` | `true`: the picture is the whole reply. `false`: it comes with her words |
| `picture.image_ref` | `"face"`: a new picture. `"previous"`: a reworking of her last one |
| `picture.aspect_ratio` | `"1:1"`, `"3:4"`, `"4:3"`, `"9:16"`, `"16:9"` or `null` |

It carries no mood, reply mode, clothing, label or reason, and it cannot choose silence.

**No answer.** When the judge is off, fails, times out or answers `null`, an open action is accepted and no picture is attached. It never blocks a reply.

**The payload** is [the context below](#the-judges-context), with no outcome on the `[用户动作]` line. It ends with the question, one of these two lines:

```
[本轮问题] 她对上面的 [用户动作] 答应还是拒绝？只回答 action_response，picture 填 null。
[本轮问题] 这一轮她要不要发一张图？只回答 picture，不发就填 null；action_response 填 null。
```

On a `propose` or a `break_up` a `[关系经过]` block stands before the question: the relationship's [arc](memory-layers.md#the-arc) and its three latest episodes, when the turn's `memory_scope` keeps relationship memory. The judge reads no [views](insights.md), no shared memory and no situation lines.

**What the reply gets.** The reply prompt has no `[inner_state]` and no reply mode, and the per-turn roll (`[this_turn]`) runs on every turn that qualifies for it. The outcome of an action reaches the reply as `[user_action]`. Two more lines close the system prompt of every 1:1 text reply, whatever its tone:

| Line | When |
|---|---|
| `[亲密度] 当前档位=第 N 档` | Always, the line the judge reads; left out when the turn's `affinity_scope` is empty |
| `[本轮图片] 你这一轮的话后面会附上一张你的照片` | Only when a picture follows her words, the picture of an accepted action included |

A turn without a picture says nothing about pictures. Group seats, voice, `/open` and event messages have neither line. [Styles](#styles) can refer to both; they stand above them in the prompt.

**Her clothing.** The judge names none. With no [wardrobe steward](#taskspde_wardrobe--the-wardrobe-steward-opt-in), only the request's `outfit` and the engine's own cases say what she wears on a 1:1 turn, and the composer's `[此刻穿着]` is otherwise `（无）`. A group turn keeps the [group director's](group-chat.md#the-director) `clothing`.

**The label.** What the user's message is comes from [`[tasks.turn_signal]`](#tasksturn_signal--the-label-on-the-users-message-opt-in), after the reply.

#### Fields

`model`, `fallback`, `retry_depth` (default `1`), `temperature`, `max_tokens`, the sampling knobs and `filter_prompt` are as on any task. The rest:

- **`mode`** has one value, `"decisions"`, which is the default, so leave the key out. Any other value, `"legacy"` included, fails the parse ([the migration note](migrating/v3-4-legacy-judge-removed.md)).
- **`timeout_secs`** (default `15`) is the limit of one attempt, one deadline from opening the call through the end of the read. An attempt that runs past it fails and the call moves to the next model in the chain. The judge's worst case is `timeout_secs × (1 + retry_depth)`; if that plus the reply exceeds `CHAT_QUEUE_GEN_TIMEOUT_SECS` (default 300), the turn ends in `generation_timeout` instead of falling back. See [Deadlines](#deadlines).
- **Reasoning.** The judge always streams. Whatever reasoning the judge's model returns is forwarded: it reaches the 1:1 stream as `reasoning` frames and is kept on the audit row, so a model that reasons by default emits frames with no rule at all. A body rule turns reasoning on:

  ```toml
  [[providers.openrouter.body]]
  tasks  = ["pde_decision"]
  params = { reasoning = { effort = "low" } }
  ```

  `reasoning = { enabled = false }` or `{ exclude = true }` (or the provider's equivalent parameter on a non-OpenRouter endpoint) turns it off. The frames come ahead of the reply (see [api-reference.md](api-reference.md)). Reasoning tokens count against the task's `max_tokens`, so raise it together with `timeout_secs`. The reply waits for the judge, so on a turn that asks it first-token latency grows by the time the judge spends thinking.

**`structured_output` field** (bool, default `true`): sends the judge call with a
`response_format` JSON-schema constraint. Set `structured_output = false` if your
provider or model rejects that parameter (some return HTTP 400) — the engine then
asks for JSON in the prompt alone and parses the reply the same way. Also available on `[tasks.group_director]`,
`[tasks.world_director]`, `[tasks.world_stories_director]`,
`[tasks.world_post]`, and `[tasks.world_comment]`, with the same default.

**`ghosting` field** (bool, default `true`): a safety switch for downstream products. Set `ghosting = false` to disable ghosting, so the companion never goes silent. Useful for products where silent turns are undesirable. With the switch off, no offline life event (`away_from_phone`, `busy`, `in_battle`, `napping`, the two gatherings, `having_sex`, and `out_shopping` for a female persona) is drawn either, and one already under way, a stored separation included, no longer silences turns (see [ghost-mechanics.md](ghost-mechanics.md#ghosting-the-engine-imposes)), and no turn ghosts on [goodwill](affinity-model.md#goodwill) ([ghost-mechanics.md](ghost-mechanics.md#ghosting-on-goodwill)).

**`ghost_chance` field** (number, default `0.0`, `[0.0, 1.0]`; outside refuses to boot): how often silence on the score happens. A turn is rolled when all of these hold:

- it carries no user action and no `image.force = true`, and is not part of a [date](activities.md);
- `ghosting` is on;
- she owes no reply, and goodwill did not just carry the turn past an offline ghost;
- the [score](ghost-mechanics.md#the-score) says ghost, after its protections: over 0.65, or over 0.85 once the session has ghosted, never before ten of the user's messages precede the turn, never a third time in a row, never within an hour of the last ghost.

At `0.0` the engine never goes silent on the score; at `1.0` it always does when the turn qualifies. A new relationship qualifies as soon as ten of the user's messages precede the turn, so from the user's eleventh message: `intrigue` at 0 and the resting patience score about 0.70, until either rises.

#### The judge's audit

Rows go to `companion_decision_events`, written fire-and-forget.

| Turn | `status` | `payload` |
|---|---|---|
| The judge was asked | How the call ended: `ok`, `empty`, `parse_error`, `upstream_error`, `gateway_error` | `{action_response, picture, nudges, reasoning}`; the text as returned when it did not parse |
| The judge was not asked, or there is none | `not_asked`, with no `generation_id` | `{"nudges": …}` |

Every 1:1 turn that gets past the offline and goodwill ghosts writes one row, with or without a judge prompt. A turn the score roll left unanswered is a `not_asked` row with action `ghost`. `proposed_action` is `NULL`.

`inputs` (JSONB) freezes the engine-computed state of the turn: intimacy rung, patience band, `relationship_status` and `cold_war`, bond/chemistry, the six raw axes, her state behind the `[需求]` line, the four needs and the six feelings as levels (`null` when none), the relationship's `goodwill` with, when a goodwill roll acted on the turn, `goodwill_roll` ([goodwill](affinity-model.md#goodwill)), and, on a turn that carries an action, the user's `fame` ([fame](affinity-model.md#fame)); the judge is shown none of these three. A turn rolled for silence adds `ghost_chance` and `ghost_roll` (`ghost` or `reply`).

Who settled an action is on the user's row, as `metadata.action.decided_by` beside `response`: `rule`, `period_roll`, `habit_roll`, `taste_roll`, `goodwill_roll`, `judge` or `default`, the first that holds in that order. No response carries it.

#### The judge's context

The user payload is built from these lines, in this order. A `propose` or a `break_up` can add `[关系经过]` after them, and the payload ends with `[本轮问题]` ([above](#what-the-judge-is-asked)). A line with nothing to say is absent unless the table says otherwise.

| Line | Body |
|---|---|
| `[角色人格]` | Her name, gender, age and MBTI, then her speech style, verbal tics and tip personality |
| `[你的物品]`, `[你的衣柜]` | Her items and her clothing |
| `[最近对话]` | The transcript of the eight rows before the user's message; `（无）` when empty |
| `[亲密度]` | `当前档位=第 N 档`, the intimacy rung. Always there |
| `[耐心]` | `当前档位=高/中/低`. Always there |
| `[关系]` | The pair's [relationship status](affinity-model.md#relationship-status) when there is one to state: `[关系] 状态=已订婚；冷战中=否`. At `none` the line is `[关系] 冷战中=是` during a cold war and absent otherwise |
| `[信号]` | Message count, hours since the last message, ghost streak, hours since the last ghost. Always there |
| `[图片能力]`, `[近期图片]` | Whether a picture is possible, and the pictures sent lately (below). Always there |
| `[需求]` | Her needs and feelings (below). Always there |
| `[近期事件]` | Her events under way (below) |
| `[身体状态]` | What accepted gives are still doing to her (below) |
| `[用户动作]` | The user's action (below) |
| `[指定穿着]` | The outfit the request named |
| `[用户最新消息]` | The user's message |

The relationship reaches the judge as these buckets, never as raw affinity numbers.

**Image-availability context line.** The context always carries exactly one line — `[图片能力] 本轮可发图=是` when `[tasks.chat_image_prompt_compose]` is configured, whether or not the request carries an `image` block, or `[图片能力] 本轮可发图=否` otherwise. Keep the token string `[图片能力] 本轮可发图=是/否` verbatim if a downstream overlay references it.

When any accepted `give` is still at work (an accepted `smoke_together`, `smoke_weed_together`, `drink_together` or `hotpot_together` counts as a give of one `cigarette`, `herb`, `alcohol` or `cuisine`, a `treat_meal`, `ask_treat_meal`, `cook_together`, `bbq_together` or `seafood_together` as one of `cuisine`, and a `treat_milk_tea` or `ask_treat_milk_tea` as one of `milk_tea`), the engine also adds a `[身体状态]` line with the persona's lingering state (e.g. `[身体状态] 3 杯「威士忌」，微醺，还在往上走`; see [API reference](api-reference.md#post-compchatsession_idmessagestream)), before `[用户动作]`; the line is absent otherwise.

**What an answer means.** The answer to an action is `accept` or `refuse`. On a refusal, whoever decided it, the reply's `[user_action]` ends with `用你自己的话回应：怎么说随你的性子，吊着对方、含糊带过都行，但别说成你同意了。`: she may be vague or teasing about it, but does not say yes. A refused `bluff`, `threaten` or `trick` and every accepted action end with `用你自己的话回应。`. A refusal drops the action's affinity line one tier (both lines for a two-line action, [affinity-model.md](affinity-model.md#refused-actions)), except on a `tip`, a social action, a `date`, a `propose`, a `break_up`, a together action the persona's world rules out, one refused only because she is on a vehicle or has a `temp_work` that holds the front, or one her period refuses (see [affinity-model.md](affinity-model.md#refused-actions)). On `bluff`, `threaten` and `trick` the answer says whether she falls for it, on `challenge`, `bet`, `play_mahjong`, `play_poker` and `challenge_cooking` whether she takes the user up on it, on `break_up` whether she agrees to it, and the `[用户动作]` line spells out what each answer means, e.g. `[用户动作] 对方威胁你（accept：你被吓到了；refuse：你没吃这一套）`, `[用户动作] 对方向你发起挑战（accept：你应战了；refuse：你没应战）`, `[用户动作] 对方想和你打麻将（accept：你答应打麻将；refuse：你没答应）` or `[用户动作] 对方向你提出分手（accept：你同意分手；refuse：你不同意分手）`. An accepted `propose` or `break_up` moves the relationship status ([affinity-model.md](affinity-model.md#transitions)), and an accepted `break_up` lands chemistry in tier −1 ([what a break-up costs](affinity-model.md#what-a-break-up-costs)).

**What a rule or a roll settles.** The engine's rules and rolls come before the judge, and their outcome is the response in effect. They run in this order: the rules that rule an action out, the period roll, the habit roll on a give, the taste roll, the goodwill roll. The next paragraph gives them in detail but for two: a together action other than `sex_together` and `custom_together` is refused while she is on [a vehicle](life-events-needs.md#on-the-move), or has a `temp_work` in front during a background ([the middle ground](life-events-needs.md#the-middle-ground)), at no cost unless another rule has already refused it, and an action that nothing before it settled, a `propose` or a `break_up` aside, takes the [goodwill roll](affinity-model.md#what-goodwill-changes), which may accept or refuse it. So where that paragraph says an action goes to the judge, any but those two takes the goodwill roll first. An action settled by any of these makes no judge call, and the `[用户动作]` line of an action the judge is asked about has no outcome on it. The endings quoted in the next paragraph are what the [scene director](#taskspde_scene--the-scene-director-opt-in) reads.

**The habit roll on a give.** When a turn's `give` is `cigarette`, `alcohol`, `herb`, `coffee`, `cuisine`, `dessert`, `ice_treat` or `milk_tea` and the persona's matching `art_metadata` key (`smoking`, `alcoholic`, `drug`, `coffee`, `gluttony`, `sugar`, `ice`, `milk_tea`) is `false`, or the `give` is `food`, `cuisine`, `dessert` or `ice_treat` and her `art_metadata.diet` is `true`, the engine rolls once before the judge runs. One time in three nothing changes. Otherwise the `[用户动作]` line ends with `，这次你不会收下` (e.g. `[用户动作] 对方递给你 1 支烟，这次你不会收下`), the judge is not asked, and the response in effect is `refuse`. The line states the outcome, not a reason. A habit key that is `true` or absent never rolls, nor does a `diet` that is `false` or absent. A `smoke_together`, `smoke_weed_together` or `drink_together` is rolled as a give of one `cigarette`, `herb` or `alcohol` is, a `treat_meal`, `ask_treat_meal`, `bbq_together` or `seafood_together` as a give of one `cuisine` and a `treat_milk_tea` or `ask_treat_milk_tea` as one of `milk_tea`, a `hotpot_together` when `hotpot` is `false`, `diet` is `true` or `fear_heat` is `true`, a `cook_together` when `cooking` is `false` or `diet` is `true`, and an `ask_treat_meal` or `ask_treat_milk_tea` also when `loves_money` is `true`, once whichever apply, and on a refusal its line ends with `，这次你不会答应`, as in `[用户动作] 对方想和你一起去抽根烟，这次你不会答应`. A `strip` whose turn `affinity_scope` is not romance-compatible (a pair at chemistry tier 5 reads as compatible, here and in every refusal below for the pair's scopes) is decided the same way, without a roll: the line ends with `，这次你不会让对方这样做` and the response in effect is `refuse`. So is a `sex_together` under the same condition, unless it says `ignore_orientation: true`, a `french_kiss`, `tease`, `lick`, `touch` or `ask_massage` under the same condition (the gestures with the [passion attribute](life-events-needs.md#the-passion-attribute)), a `body_wash_together` or a `hot_tub_together` under the same condition, and a `toilet_together` to a machine persona (`art_metadata.species` `"robot"` or `"android"`), with the line ending `，这次你不会答应`, as in `[用户动作] 对方想和你上床，这次你不会答应`; no other together action is refused for the pair's scopes, the other naturism ones (a shower, a bath, a free dive, the naked ride, yoga, hike, hot spring, dance and massage, and catching fish naked) included. A `sex_together` that names its act reads `[用户动作] 对方想和你上床：「{name}」`; one asked without protection (`protection: false`) reads `[用户动作] 对方想和你上床，不戴套`, or `对方想和你上床，不戴套：「{name}」` with an act. So is a together action whose event does not fit the persona's world: a `fight_together`, `cycle_together`, `disco_together`, `hot_tub_together`, `view_house_together`, `high_speed_rail_together` or `buy_car_together` to a persona whose world (`art_metadata.setting`) lacks its event ([her world](life-events-needs.md#her-world)), with the same ending (`[用户动作] 对方想和你一起去战斗，这次你不会答应`, `[用户动作] 对方想和你一起骑单车，这次你不会答应`), and a `toilet_together` in `no_toilets`, a world without toilets ([world rules](life-events-needs.md#world-rules)); that refusal drops no line. A world refuses, the same way and at no cost, what does not exist in it: a `give` of `gun` in `no_firearms` and of `knife` or `gun` in `atlantis` (`[用户动作] 对方递给你 1 把防身的枪，这次你不会收下`), and an `ask_wear` of a style `no_underwear`, `no_outerwear` or `leaf_clothes` rules out (`[用户动作] 对方想让你换上女仆装（accept：换上；refuse：不换），这次你不会答应`). So is, during her period ([her cycle](life-events-needs.md#her-cycle)), a `sex_together` with protection, or a together action that happens in water (`swim_together`, `scuba_dive_together`, `surf_together`, `windsurf_together`, `hot_spring_together`, `shower_together`, `bath_together`, `body_wash_together`, `hot_tub_together`, `free_dive_together`, `hot_spring_naked_together`), that none of these rules refused, two times in three by a roll, with the same ending (`[用户动作] 对方想和你一起游泳，这次你不会答应`); that refusal drops no line either, and the other third goes to the judge as usual. So is a `propose` on a genome instance unless the pair's status is `dating`, `fwb` or `situationship` (on a BYOC instance it goes to the judge), and a `break_up` unless the status is breakable, or any `break_up` on a BYOC instance ([affinity-model.md](affinity-model.md#transitions)): the line ends with `，这次你不会答应`, as in `[用户动作] 对方向你求婚，这次你不会答应`, and the refusal drops no line and moves no status. So is a `date` the [gate](activities.md#the-gate) turns down (a `mid` date below bond tier 2, or any date while she is offline, on another date, or has a `temp_work` in front during a background): the line ends with `，这次你不会答应`, as in `[用户动作] 对方邀请你去约会：地点「海边」，安排「看海」，大约 4 小时，这次你不会答应`. So is an `ask_strip` from a pair whose turn `affinity_scope` is not romance-compatible, as a `strip` is, with the line ending `，这次你不会答应`; an `ask_strip` the rules let through reads what a yes means at the pair's chemistry tier, as in `[用户动作] 对方想让你把衣服脱了（accept：脱到只剩内衣；refuse：不脱）` ([asking her to strip](life-events-needs.md#asking-her-to-strip)). So is an `ask_wear` of `lingerie` or `sexy_pajamas` from such a pair, with no bypass, the line ending `，这次你不会答应`; every `ask_wear` reads what a yes means, as in `[用户动作] 对方想让你换上女仆装（accept：换上；refuse：不换）`, for `topless` `（accept：上身脱光，下身不动；refuse：不脱）`, for `leaf` `对方想让你只用几片树叶遮住身体（accept：只用几片树叶遮着；refuse：不换）`, and for `foam` `对方想让你只用泡沫遮住身体（accept：只用泡沫遮着；refuse：不换）` ([asking her to change](life-events-needs.md#asking-her-to-change)). Last, when none of these rules refused, the taste roll: an action one of the persona's `art_metadata.dance`, `naturism`, `risky`, `bet`, `underwear`, `fighting`, `camping`, `sea_activities`, `water` or `jewelry` keys reads (a dance; a naturism together action or an `ask_wear` of `towel`, `leaves`, `leaf`, `foam` or `naked_apron`; an `ask_wear` of `underwear`, which reads `underwear` unless it is `"neutral"` and `naturism` then, or of `lingerie`, which reads `underwear` when it is not `"neutral"`; a thrill together action or an `ask_wear` of `topless`; a `bet`, which reads `bet` unless it is `"neutral"` and `risky` then; a `play_mahjong` or `play_poker`, which reads `bet` unless it is `"neutral"` and nothing then; a `fight_together` or `spar_together`, which reads `fighting` unless it is `"neutral"` and `risky` then; a `camp_together`, which reads `camping`; a `surf_together`, `windsurf_together` or `scuba_dive_together`, which reads `sea_activities` unless it is `"neutral"` and `risky` then; a `swim_together`, which reads `water` when it is not `"neutral"`; a `give` of `jewelry`, `necklace` or `gem`, or an `ask_wear_accessory` of `necklace` or `earrings`, which reads `jewelry` when it is not `"neutral"`) is rolled once. `loves_money: true` reads a `tip` and a `give` of a valuable as `"love"`, a `jewelry`, `necklace` or `gem` only while `jewelry` is `"neutral"`; `fear_cold: true` lowers the taste of a ski one step, and `fear_heat: true` that of a naked hot spring, and reads a sauna, a hot spring and sunbathing as `"dislike"`; an action is rolled once, whatever reads it. A key that says `"dislike"` refuses it two times in three, with the line ending `，这次你不会答应`; one that says `"love"` accepts it two times in three, with the line ending `，这次你会答应` (as in `[用户动作] 对方想和你一起跳探戈，这次你会答应`) and the response in effect `accept`. The other third, and a `"neutral"` or absent key, go to the judge as usual ([what she loves and dislikes](life-events-needs.md#what-she-loves-and-dislikes)). A `sex_together` asked without protection takes this roll too, on one taste folded from `risky` and `is_virgin` (`love` with `is_virgin: true` is neutral; `is_virgin: true` without `love` is dislike), with the same endings, as in `[用户动作] 对方想和你上床，不戴套，这次你会答应` ([the passion group](life-events-needs.md#the-passion-group)). A dance that names its style reads `[用户动作] 对方想和你一起跳探戈`; a custom one quotes the user's name for it, `对方想和你一起跳「竹竿舞」`. The judge's `[角色人格]` block does not list these keys. See [life-events-needs.md](life-events-needs.md#persona-settings).

**Needs context line.** On every judged turn the context carries one `[需求]` line, before `[身体状态]`: her state as the turn starts, before its message, given by the engine. The judge reads it and rates nothing. Three needs are always on it, each 低, 中 or 高: `[需求] 社交欲=低 情感需求=高 外出=中` (`social`, `emotional`, `outing`). ` 享受=高` follows only when `indulgence` is `high`, and its absence reads as "not high". Then comes each feeling that is at `mid` or `high`, as 中 or 高, in the order 焦虑 (`anxiety`), 低落 (`dejection`), 烦躁 (`irritability`), 害怕 (`fear`), 兴奋 (`elation`), 玩心 (`play`); a feeling at `low` is left out: `[需求] 社交欲=高 情感需求=中 外出=中 享受=高 焦虑=中 低落=高 害怕=中 兴奋=高 玩心=中`. Before a state has been stored for her the line is `[需求] 尚未判定`. The reference prompt tells the judge how to read the line. What the state is and what the reply takes from it is in [her needs and feelings](#her-needs-and-feelings).

**Event context line.** While an event drawn through the [events route](api-reference.md#post-v2compsessionsession_idevents) is under way, the judge context carries one `[近期事件]` line, after `[需求]` and before `[身体状态]`. It lists the background, her period or a late period ([her cycle](life-events-needs.md#her-cycle)), then the incident, joined by `；`: `[近期事件] 长途旅游（2 天前开始，约 3 天后结束）；在看书（不到 1 小时前开始，约 2 小时后结束）`. Spans under an hour read `不到 1 小时`, under 48 hours whole hours, from 48 hours whole days. After an offline stretch (`away_from_phone`, `busy`, `in_battle`, `napping`, `bros_gathering`, `sis_gathering`, `having_sex`, and `out_shopping` for a female persona), in a session whose messages it ghosted and before the persona has written a message with text there, the line ends with `{label}（{span}前结束，期间对方的消息你没有回）`. After a stored separation (`taking_space`, from the retired ask for space), in the session of that choice and until the persona has written a message with text there, the line ends with `说好暂时分开（{span}前结束，期间对方的消息你没有回）` when the user wrote during it, or `说好暂时分开（{span}前结束，对方等到了约定之后）` when they honoured it; the reply's `- 刚才：` text follows the same split (the two `taking_space` rows below). After a false alarm (`period_scare`, `pregnancy_scare`), in the session that told it and before the persona has written a message with text there, it ends with `{label}（{span}前结束，结果是虚惊一场）`. With both, the offline item comes first. After a [date](activities.md#back-in-the-main-chat), in the session the invitation was sent in and until the persona has written a message with text there, the line ends with `和对方约会（{span}前结束）`, after any of the above. `{label}` and `{text}` are given per kind in the table below. A text turn's reply carries `- 正在经历：…` under `[now]` (background, her cycle and incident) and, after such a stretch or false alarm, a `- 刚才：{text}` line, with or without the LLM judge; `/open` greetings and event messages carry the same lines. With both, the two texts share the line, the offline text first, joined by `；`: `- 刚才：小睡了一会儿，对方那时发来的消息你现在才看到；以为月经没来，后来来了，是虚惊一场`. The lines are absent when there is nothing to say. On a date's own turns, `- 正在经历：` reads the date as an incident (`和对方约会（约 3 小时后结束）`), and a `- 约会：地点「{place}」；安排「{content}」` line follows it. An event moves her needs and feelings once, as it starts, by its kind: `want_to_go_out` raises `outing`, `want_quarrel` raises `irritability`, a gathering lowers `social`, and most kinds move nothing ([life-events-needs.md](life-events-needs.md#needs)). [The cooldown of a together action](life-events-needs.md#the-cooldown-of-a-together-action) is not an event under way: neither this line nor `正在经历` names it, except `正在经历` on the turn that starts it. The judge reads the line for what it decides and rates nothing.

| Kind | `{label}` | `{text}` |
|---|---|---|
| `away_from_phone` | `没看手机` | `有段时间没看手机，对方那时发来的消息你现在才看到` |
| `busy` | `正在忙` | `一直在忙，对方那时发来的消息你现在才看到` |
| `in_battle` | `在打一场硬仗` | `在打一场硬仗，对方那时发来的消息你现在才看到` |
| `napping` | `小睡` | `小睡了一会儿，对方那时发来的消息你现在才看到` |
| `out_shopping` (female persona) | `在逛街` | `在逛街，对方那时发来的消息你现在才看到` |
| `bros_gathering` | `兄弟聚会` | `去了兄弟聚会，对方那时发来的消息你现在才看到` |
| `sis_gathering` | `姐妹聚会` | `去了姐妹聚会，对方那时发来的消息你现在才看到` |
| `having_sex` | `在做爱` | `在做爱，对方那时发来的消息你现在才看到` |
| `taken_away` | `被带走了` | `被带走关了一阵，对方那时发来的消息你现在才看到` |
| `taking_space` (the user wrote during it) | `说好暂时分开` | `你们之前说好分开一阵，现在时间到了；对方那时发来的消息你现在才看到` |
| `taking_space` (the user honoured it) | `说好暂时分开` | `你们之前说好分开一阵，现在时间到了，你们重新开始联系` |
| `period_scare` | `月经没来` | `以为月经没来，后来来了，是虚惊一场` |
| `pregnancy_scare` | `验出怀孕` | `验出两条杠，后来复查是虚惊一场` |
| `on_a_date` (after a date, in the session the invitation was sent in) | `和对方约会` | `你们刚约会回来（{place}，{content}）` |

The kinds with no aftermath text have no row above: `看中了一个包` (`saw_bag`), `看中了一件衣服` (`saw_clothes`) and `为分开的事闹得不愉快` (`fell_out`, the one-hour falling-out over the retired ask for space, found only in stored data). While they last, their label appears in the usual `[近期事件]` and `- 正在经历：` lines.

**Stage cues of the new kinds and the life choices.** Like every event message, these are the final `user` turn of the generation request. The engine owns them and they are not persisted. `{p}` is the persona's `tip_personality`, trimmed; the rung is the session's intimacy rung. The gatherings are never told and have no cue. The cues of the older kinds are documented in [life-events-needs.md](life-events-needs.md#how-she-tells-it), [Offline kinds](life-events-needs.md#offline-kinds) and [False alarms](life-events-needs.md#false-alarms); this table covers only the new kinds and the life choices.

| What she tells | When | Cue |
|---|---|---|
| `saw_bag` | rung 1 | `（你在逛街，随手看到一个挺好看的包。）` |
| `saw_bag` | rung 2 and up, no `tip_personality` | `（你在逛街，看到一个特别喜欢的包，很想要。）` |
| `saw_bag` | rung 2 and up, with `tip_personality` | `（你在逛街，看到一个特别喜欢的包，很想要。代入你「{p}」的打赏人格，把这份心动告诉对方。）` |
| `saw_clothes` | rung 1 | `（你在逛街，随手看到一件挺好看的衣服。）` |
| `saw_clothes` | rung 2 and up, no `tip_personality` | `（你在逛街，看到一件特别喜欢的衣服，很想要。）` |
| `saw_clothes` | rung 2 and up, with `tip_personality` | `（你在逛街，看到一件特别喜欢的衣服，很想要。代入你「{p}」的打赏人格，把这份心动告诉对方。）` |
| `out_shopping` | female persona, rung 2 and up (below rung 2 she is not told) | `（你接下来要出门逛街，这段时间顾不上看手机。）` |
| `out_shopping` | any other persona | `（你正在外面逛街。）` |
| her message on a cold war | a patience streak started a [cold war](life-events-needs.md#the-cold-war) | `（你对对方的耐心被磨光了。你决定不再给对方好脸色，告诉对方你现在不想好好说话。）` |
| her confession | the `confess` trigger fired | `（你发现自己喜欢上对方了。你决定郑重地向对方告白，问对方愿不愿意和你在一起，希望对方给你一个答复。）` |
| her reply to the yes (`confess`) | the user accepted | `（对方答应了你的告白。）` |
| her reply to the no (`confess`) | the user declined | `（对方拒绝了你的告白，你心里很难受。）` |
| her offer of a partnership | the `partner_up` trigger fired | `（你越来越觉得对方是值得托付的人。你决定郑重地提出和对方结成伙伴，希望对方给你一个答复。）` |
| her reply to the yes (`partner_up`) | the user accepted | `（对方答应了和你结成伙伴。）` |
| her reply to the no (`partner_up`) | the user declined | `（对方没有答应和你结成伙伴，你有点失落。）` |
| her ask to break up | the `break_up` trigger fired | `（这段冷战让你心灰意冷。你决定郑重地向对方提出分手，希望对方给你一个答复。）` |
| her reply to the yes (`break_up`) | the user accepted | `（对方同意了分手。）` |
| her reply to the no (`break_up`) | the user declined | `（对方不同意分手，你们还在冷战。）` |
| her ask to sleep together | the `sleep_together` trigger fired | `（你们最近越来越亲密，你很想和对方更进一步。你决定主动开口，问对方愿不愿意和你上床，希望对方给你一个答复。）` |
| her reply to the yes (`sleep_together`) | the user accepted | `（对方答应了你的邀请。）` |
| her reply to the yes (`sleep_together`) | the same, on [her ovulation day](life-events-needs.md#her-ovulation-day) | `（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）` |
| her reply to the no (`sleep_together`) | the user declined | `（对方拒绝了你的邀请，你有点失落。）` |
| her reply to the yes (`sleep_together`) | the user accepted an ask [without protection](life-events-needs.md#her-ask-without-protection) | `（对方答应了你的邀请，你们这次不戴套。）` |
| her reply to the yes (`sleep_together`) | the same, on her ovulation day | `（对方答应了你的邀请，你们这次不戴套，想来得粗暴、激烈一点。）` |
| her reply to the yes (`sleep_together`) | the same, with `no_contraception` among her worlds, on any day | `（对方答应了你的邀请，你们这次想来得粗暴、激烈一点。）` |
| her ask to sleep together, [out of temper](life-events-needs.md#out-of-temper) | the check out of temper passed, or the ask took the place of a `sudden_desire` | `（你心里憋着一股火，不想讲道理，只想和对方狠狠做一场，把火发泄出来。你直接开口，问对方来不来，希望对方给你一个答复。）` |
| her reply to the yes (`sleep_together`, out of temper) | the user accepted | `（对方答应了。你火气还没消，你们现在就上床，这次不戴套。）` |
| her reply to the yes (`sleep_together`, out of temper) | the same, with `no_contraception` among her worlds | `（对方答应了。你火气还没消，你们现在就上床。）` |
| her reply to the yes (`sleep_together`, out of temper) | the user accepted on her ovulation day | `（对方答应了。你火气还没消，你们现在就上床，这次不戴套，想来得粗暴、激烈一点。）` |
| her reply to the yes (`sleep_together`, out of temper) | the same, with `no_contraception` among her worlds | `（对方答应了。你火气还没消，你们现在就上床，想来得粗暴、激烈一点。）` |
| her reply to the no (`sleep_together`, out of temper) | the user declined | `（对方没有答应，你的火气还没消。）` |
| her ask to fall asleep together | the `fall_asleep_together` trigger fired | `（你们最近越来越亲近，你很想今晚和对方睡在一起，只是躺在一起睡觉。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）` |
| her reply to the yes (`fall_asleep_together`) | the user accepted | `（对方答应了，你们现在一起躺下睡觉。）` |
| her reply to the no (`fall_asleep_together`) | the user declined | `（对方拒绝了你的邀请，你有点失落。）` |
| her proposal | the `propose` trigger fired | `（你越来越确定想和对方共度一生。你决定郑重地向对方求婚，希望对方给你一个答复。）` |
| her reply to the yes (`propose`) | the user accepted | `（对方答应了你的求婚。）` |
| her reply to the no (`propose`) | the user declined | `（对方拒绝了你的求婚，你心里很难受。）` |
| her suggestion of a trip | the `travel_together` trigger fired | `（你们最近相处得很舒服，你很想和对方一起出去走走。你决定主动开口，提议一起去旅行，希望对方给你一个答复。）` |
| her reply to the yes (`travel_together`) | the user accepted | `（对方答应了和你一起去旅行，你们接下来要一起玩 {span}。）`, `{span}` being the trip's length |
| her reply to the no (`travel_together`) | the user declined | `（对方没有答应和你一起去旅行，你有点失落。）` |
| her ask for a bath together | the `bathe_together` trigger fired | `（你们最近越来越亲密，你很想和对方一起洗个澡。你决定主动开口，问对方愿不愿意和你一起洗，希望对方给你一个答复。）` |
| her reply to the yes (`bathe_together`) | the user accepted and it turned out a bath | `（对方答应了和你一起洗澡，你们现在一起泡在浴缸里。）` |
| her reply to the yes (`bathe_together`) | the user accepted and it turned out a shower | `（对方答应了和你一起洗澡，你们现在一起站在花洒下。）` |
| her reply to the no (`bathe_together`) | the user declined | `（对方没有答应和你一起洗澡，你有点失落。）` |
| her offer of a body wash | the `body_wash_together` trigger fired, in a shower her ask started | `（你们正一起淋浴。你想更进一步，用自己的身体帮对方打上泡沫、慢慢搓洗。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）` |
| her reply to the yes (`body_wash_together`) | the user accepted | `（对方答应了，你现在用自己的身体帮对方打泡沫、搓洗。）` |
| her reply to the no (`body_wash_together`) | the user declined while she is in a `showering_together` | `（对方没有答应，你们继续一起淋浴。）` |
| her offer of a hot tub | the `hot_tub_together` trigger fired, in a bath her ask started | `（你们正一起泡澡。你想换到按摩浴缸里，和对方一起泡在水流里。你决定主动开口，问对方愿不愿意，希望对方给你一个答复。）` |
| her reply to the yes (`hot_tub_together`) | the user accepted | `（对方答应了，你们现在一起泡在按摩浴缸的水流里。）` |
| her reply to the no (`hot_tub_together`) | the user declined while she is in a `bathing_together` | `（对方没有答应，你们继续一起泡澡。）` |
| her reply to a late no (either) | the user declined once that shower or bath is no longer what she is doing | `（对方没有答应。）` |
| her invitation to a meal | the `eat_together` trigger fired | `（你们最近相处得很舒服，你想和对方一起吃顿饭。你决定主动开口，约对方一起吃饭，希望对方给你一个答复。）` |
| her reply to the yes (`eat_together`) | the user accepted | `（对方答应了和你一起吃饭，你们现在坐下来一起吃。）` |
| her reply to the no (`eat_together`) | the user declined | `（对方没有答应和你一起吃饭，你有点失落。）` |
| her invitation to a formal dinner | the `formal_dinner` trigger fired | `（你们最近越来越亲密，你很想和对方好好吃一顿正式的大餐。你决定主动开口，约对方一起去，希望对方给你一个答复。）` |
| her reply to the yes (`formal_dinner`) | the user accepted | `（对方答应了和你一起吃正式大餐，你们现在已经入座。）` |
| her reply to the no (`formal_dinner`) | the user declined | `（对方没有答应和你一起吃正式大餐，你有点失落。）` |
| her ask to be bailed out | the `bail_out` trigger fired ([the arrest](life-events-needs.md#the-arrest)) | `（你刚才被警察拦下问话，结果被抓了。你联系对方，问对方愿不愿意来保释你，希望对方给你一个答复。）` |
| her reply to the yes (`bail_out`) | the user accepted | `（对方答应保释你，你被放出来了。）` |
| her reply to the no (`bail_out`) | the user declined | `（对方没有保释你。你被带走了，要关上十二个小时，这段时间你联系不上对方。）` |

**Recent-image context line.** The judge context also always carries exactly one
`[近期图片] 最近8条消息内已发图=<n> 张；上一条 AI 消息是图片=<是/否>（以本行计数为准，对话记录里的图片标记仅供参考）`
line. The engine counts these from the stored rows so the judge never has to
tally image markers in the transcript itself — the parenthetical tells the model
to trust this line over its own counting. The window is the last **8 rows**, not
8 turns. A [withheld picture](api-reference.md#a-withheld-picture) counts as one
sent, in both halves of the line, though the transcript does not show it.
Prompt authors writing a custom `filter_prompt` receive this line
whether or not they reference it; keep the token string verbatim if a downstream
overlay parses it.

#### Her needs and feelings

With a judge prompt set, the engine keeps a state for each persona: four needs, `social`, `emotional`, `outing` and `indulgence`, and six feelings, `anxiety`, `dejection`, `irritability`, `fear`, `elation` and `play`, each read as `low`, `mid` or `high`. A need rests at `mid` (`indulgence` at `high` for a persona with a habit key set to `true`) and a feeling at `low`. The state moves with a label on the user's message, with the message itself, with what she accepts, with her life events as they start and with time ([life-events-needs.md](life-events-needs.md#needs)). The label comes from [`[tasks.turn_signal]`](#tasksturn_signal--the-label-on-the-users-message-opt-in), after the reply. Every 1:1 text turn that gets past the offline and goodwill ghosts stores the state on the turn's user row, as `metadata.needs`, before the reply is written, also when the judge is not asked or fails. A deployment without a judge prompt keeps no state, and of what follows only the woken line applies to it.

The reply prompt of a 1:1 text turn reads her state as that turn leaves it, after its message:

- **Her needs** are a line of `[character_state]`, `- 此刻的需要：…`, in the order `social`, `emotional`, `outing`, `indulgence`, joined by `；`. A need is worth saying when it is `low` or `high` (不想跟人打交道 / 想找人说说话, 心里挺满足 / 很想被在乎, 只想待在屋里 / 想出门走走); `indulgence` only at `high`, naming one of her habit keys set to `true`, from 很想抽根烟 for `smoking` to 很想下厨做顿饭 for `cooking`, or 很想放纵一下 with none. It is said on the turn it arrives at that level, and after that with a chance of 0.7 to the power of the times it has been said there: 0.7, then 0.49. A need left unsaid is off the line, and with none said the line is absent. A turn she answers without text (a ghost, a picture alone) says nothing and counts nothing as said, so what arrived on it is said by her next reply.
- **Her feelings** are never on that line. Each feeling at `mid` or `high` adds one fixed line to `[mood]`, after the directives affinity puts there, on every turn the level holds; the block renders when either has a line, and her lines do not depend on the turn's `affinity_scope`:

  | feeling | `mid` | `high` |
  |---|---|---|
  | `anxiety` | `你心里有点不踏实，话里会多一点确认` | `你心里发慌，定不下神：语气发紧，容易多想` |
  | `dejection` | `你有点提不起劲，语气淡淡的` | `你心情很低落：没什么兴致，也不强撑着热情` |
  | `irritability` | `你有点烦，耐心比平时少` | `你心里很烦：语气冲，但不是冲着对方` |
  | `fear` | `你心里有点怕，想有人陪着说说话` | `你很害怕，没有安全感：话里发紧，想要有人在` |
  | `elation` | `你心情不错，话里带着轻快` | `你正高兴着，藏不住：语气上扬，爱接话` |
  | `play` | `你有点想逗人，话里带点玩笑` | `你玩心很重：爱开玩笑、接梗、故意逗对方` |

  The four negative ones come first, in the table's order, and while any of them is at `mid` or `high` the lines of `elation` and `play` are left out. A `mean` reply leaves out the `irritability` line, and a reply in the `emotional`, `erotic` or `drowsy` tone has no `[mood]`, so none of them ([tones](#tones--chat-tones-chat-task-only)).
- **Reply length.** `irritability` or `dejection` at `high` drops `[reply_length]` one tier; the lowest tier stays the lowest.
- **A message that woke her.** A persona whose card sets a valid `timezone` sleeps six hours of every day on that clock ([life-events-needs.md](life-events-needs.md#sleep)). On a turn whose message woke her, and on the turns that follow it in the same run of messages inside her window, `[now]` carries `现在是你睡觉的时间，你是被这条消息弄醒的：带着睡意` right under the clock line. The line needs no judge, and the judge's context says nothing of her sleep. A reply in any tone carries it.

A group turn, an `/open` greeting and an event message get none of these lines. A voice call renders the four needs of its first turn whole, as `此刻的需要：…` inside its `[身体状态]` block, and none of the rest.

### `[tasks.turn_signal]` — the label on the user's message (opt-in)

After a 1:1 chat turn she answered, one call reads the user's message as one label, and the engine applies the label to [her state](#her-needs-and-feelings). The reply is written by then, so `[mood]` changes from the next turn.

**Without a judge prompt this section does nothing.** Her state is stored only when `[tasks.pde_decision].filter_prompt` is set, so without one there is nothing to label: no call is made, and boot logs no warning about it.

- **On** when the block is present, its `filter_prompt` is a plain string that is not blank, and `[tasks.pde_decision]` has a judge prompt. There is no built-in prompt.
- **Fields**: `model`, `fallback`, `retry_depth` (default `1`; `fallback` is cut to that many), `temperature`, `max_tokens`, the sampling knobs, `filter_prompt` and `timeout_secs` (default `120`, for the whole call with its fallbacks). No tiers.
- **When it runs.** In the chat turn's post-processing, after a 1:1 chat turn, a [date](activities.md)'s included, that she answered. Not after a button pressed without words, a picture sent without words, a turn left unanswered, a group turn or a voice turn.
- **The call.** System message: the `filter_prompt`. User message: `[最近对话]`, the judge's transcript of the rows before the message (`（无）` when empty), then `[用户最新消息]`, the message.
- **The answer** is JSON, `{"signal": "<label>"}` or `{"signal": null}`; code fences and prose around the object are tolerated. The labels are `affectionate`, `playful`, `vulnerable`, `reassuring`, `cold`, `distant`, `conflict`, `hostile`, `struggling`, `fear_separation`, `fear_death`, `fear_concern`, `fear_general` and `neutral`. The prompt has to say what each one means, as the example does. Anything else is no label.
- **The write.** The label is applied once, to the state on that user row. It is dropped when a later user message has been stored by then.

Without the task her state moves with time, with the message itself, with what she accepts and with her life events, and with no label. What each label moves is in [life-events-needs.md](life-events-needs.md#needs).

**Cost.** One call per such turn, off the reply path. **Audit.** An answered call is a row in `engine.llm_generations` under the task name `turn_signal`. The task name is one of the engine's known task names.

The shipped example block is commented out in `examples/model_config.d/affinity.toml` and `examples/model_config.toml`, after `chat_reaction`. Call site: `crates/eros-engine-server/src/pipeline/signal.rs::label`, from `pipeline::post_process::run_with`.

### `[tasks.pde_wardrobe]` — the wardrobe steward (opt-in)

The wardrobe steward is a task beside the judge whose one answer is what the character is wearing in the picture about to be drawn. In the turn it is called, its answer goes to the image composer's `[此刻穿着]` and, on a 1:1 turn that answers with text and a picture, to that turn's reply prompt as her outfit line (**when it is asked**, below); for the 45 minutes after that picture, later reply prompts carry it as her outfit.

Without the task, what dresses her on a 1:1 turn is the request's `outfit`, the engine's own cases and an accepted `ask_wear` (below). A group turn has its director's `clothing`. `[此刻穿着]` is `（无）` when nothing has dressed her.

- **On** when the block is present, its `filter_prompt` is a plain string that is not blank, and `[tasks.chat_image_prompt_compose]` is configured. There is no built-in prompt: an absent or blank `filter_prompt` leaves the steward off. It is asked only for a picture, so a block with a prompt and no composer is inert, with one boot WARN (`"model_config: [tasks.pde_wardrobe] is configured but [tasks.chat_image_prompt_compose] is not — the wardrobe steward is inert"`).
- **Fields** as on `pde_decision`: `model`, `fallback`, `retry_depth` (default `1`), `temperature`, `max_tokens`, the sampling knobs, `filter_prompt`, `timeout_secs` (default `15`, the limit of one attempt) and `wait_secs` (default `2`, `1..=3600`: how long a text reply waits for the answer, below). No tiers.
- **The call.** System message: the `filter_prompt`. User message: the payload below. One attempt per model down `[model] + fallback`; a model error, a timeout, or an answer that is empty once sanitized moves to the next model.
- **When it is asked.** Once for a picture, on every path. For a picture without a text reply, a group turn's, an event message's and a message she sends on her own, inside the picture's own work. On a 1:1 turn that answers with text and a picture (`reply_text_image`) it is asked ahead of the reply, after the image describe and the input filter, and the turn waits for it up to `wait_secs`. A conclusion inside the wait is read by that turn's reply and its picture alike: the answer is the reply's outfit line and the composer's `[此刻穿着]`, and a chain that gave no answer leaves both as they are without one. When the wait runs out, the reply is built without the answer and the same call goes on to dress the picture. The first text of such a turn is later by the steward's call.
- **The answer** is plain text, one short line saying what she is wearing, no JSON. It is made one line: prompt-section headers, brackets and control characters are dropped, and it is cut to 200 characters.
- **Fail-open.** A chain that ends without an answer leaves `[此刻穿着]` at the line the engine stored for a together action, inside its 45 minutes, and otherwise at `（无）`, where the composer dresses her as it does whenever the slot is empty; on the picture of an accepted `ask_wear` it falls back to the ask's line instead (below). The picture is never blocked.

**Who dresses her.** Every picture the chat pipeline draws — a 1:1 turn's (chosen by the judge, forced, or the picture of an accepted action, in a date as well), a group turn's, where the speaker is the one dressed, and an event message's — takes `[此刻穿着]` from the first of these that is set:

1. the engine's own clothing: a naturism kind, a streak, sex (with [the coat](life-events-needs.md#the-coat) for a persona who fears the cold), the swimsuit ladder, the sauna's ladder, a towel, what she kept on into a wet together event ([the composer](#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns)), all of these only on the turn that starts the action and for as long as a `having_sex_together`, or an `asleep_together` whose ask carried `fkk`, lasts; and an accepted `ask_wear`'s swimsuit, towel, `leaf` or `foam`, or, with the steward off, its line (below);
2. on an accepted `ask_wear_accessory`, her stored outfit, when it was stored in the last 45 minutes and is not blank, whoever dressed her (below);
3. the turn's own clothing: a named `outfit`, an accepted `strip` or `ask_strip`, a `strip` event;
4. the steward's answer;
5. with the steward on, an accepted `ask_wear`'s line, when the steward gave no answer (below);
6. her stored outfit, when the engine wrote it in the last 45 minutes (**her stored outfit**, below): with the steward off, or after a chain that gave no answer; never on the picture of an accepted `ask_wear`;
7. nothing: `（无）`.

The steward is asked only when the first three are unset; nothing else decides whether it runs, so a turn that draws nothing makes no call, and neither does a picture already dressed. A persona whose `art_metadata.setting` is `unclothed`, or an array with it, has the engine's line 什么都没穿 on every picture, over every other source, so the steward is never asked for her ([a world without clothes](life-events-needs.md#a-world-without-clothes)). In `battle_maidens`, on the turn that starts a `fighting_together` or a `sparring_together`, whichever line wins is shown in `[此刻穿着]` with `，在战斗中被撕破了大半` after it, `衣服在战斗中被撕破了大半` when the slot would be empty, and 什么都没穿 or the coat line as it is; the row's `inputs.clothing` keeps the untorn line and her stored outfit takes the torn one ([the battle maidens' world](life-events-needs.md#the-battle-maidens-world)). While her own `doing_makeup` or `changing_clothes` is the foreground, whichever line wins is shown with `，解开了一半` after it (not on a turn an accepted `ask_wear` or a passion act dresses), `衣服，解开了一半` when the slot would be empty, for any pair, and 什么都没穿, 半裸 or a line already half undone as it is; a persona whose `decorum` is `"love"` is not half undone during makeup ([doing her makeup, changing clothes](life-events-needs.md#doing-her-makeup-changing-clothes)). A source that is set but blank still wins: the slot reads `（无）` and the steward is not asked. With the steward on, the [group director's](group-chat.md#the-director) `clothing` is not used. The judge still sees `[你的衣柜]`, and the reply still lists her wardrobe.

**An accepted `ask_wear`.** The picture of an accepted [`ask_wear`](life-events-needs.md#asking-her-to-change) is dressed for the ask, over any event under way, for that one picture:

- **`swimsuit`, `towel`, `leaf` and `foam`.** The engine writes them, and the steward is not asked: the swimsuit ladder's line for the persona and the pair, without its 什么都没穿 (from chemistry 0.95 it stays on tier 5's suit), the towel, loose for a romance-compatible pair, and 身上只用几片树叶遮着 or 身上只用泡沫遮着 for any pair; [a pair at chemistry tier 5](life-events-needs.md#a-pair-at-chemistry-tier-5) that is not compatible reads as a compatible one at tier 3 for the first two. A `swimsuit` for a persona whose `gender` is neither `female` nor `male`, whom the ladder does not dress, goes to the steward as the styles below do.
- **Every other style, and no style, asks the steward**, with `[对方想让她换上]` in its payload (below), and its answer dresses her.
- **`fkk` on the ask.** The steward is asked, or not, exactly as for the ask without it. The half-undressed line goes over whatever dresses her, when `[此刻穿着]` and her reply's outfit line are written; the row's `inputs.clothing` and her stored outfit hold the outfit alone ([asking her to change](life-events-needs.md#asking-her-to-change)).
- **The ask's line.** The engine also writes a line for the ask: the style's words (a custom name quoted, 「{name}」; `泳衣` for the swimsuit the ladder does not dress), and for `topless` 上身什么都没穿，下半身还是原来的：{the clothing of her last picture} (that picture's line as it is when it was itself `topless`; 上身什么都没穿 with no last picture or one whose slot was empty). `favorite` and no style have no line. With the steward on, the line is the fallback when the chain gives no answer, so `favorite` and no style then read `（无）`. With the steward off, the line dresses her directly, and for `favorite` and no style the slot is `（无）`.

The row records `clothing_source` `engine` for the ladders, the towel, the lines of `leaf` and `foam` and the ask's line, `steward` for the steward's answer and `plan` for the turn's own clothing, and the style as `inputs.wear` ([LLM audit](llm-audit.md#enginechat_images_events)).

**An accepted `ask_wear_accessory`.** On an accepted [`ask_wear_accessory`](life-events-needs.md#asking-her-to-put-something-on) the line that wins above is followed by the accessory's words, `{line}，{words}` (`女仆装，戴着项链`), in the picture and in the reply's outfit line, with or without a picture; a line that already has the words is left as it is, and a blank line or none gets nothing. Over her stored outfit the steward is not asked, so her clothes do not change on that turn; otherwise the steward is asked or not as on any picture, and its payload has no `[对方想让她换上]`. `[此刻状态]` ends with `刚戴上对方想看的项链，正在给对方看`, in the accessory's own verb and word (`刚涂上对方想看的口红` for lipstick, `刚穿上对方想看的丝袜` for stockings), and `[最近场景]` is sent as on any picture. Over her stored outfit the row records that outfit's `clothing_source` and `wear`, and the accessory as `inputs.accessory`.

**What it reads.** The user message holds these sections, in this order, each written as the composer's payload writes its own (`[label]`, a newline, the body, a blank line), `（无）` for an empty body:

| Section | Body |
|---|---|
| `[人物外观]` | `art_metadata.appearance`, as the composer receives it |
| `[穿搭设定]` | `art_metadata.clothing`, her dressing brief ([character card](eros-character/eros-character-v2.0.md#art_metadata)) |
| `[幸运色]` | `art_metadata.lucky_color`, her lucky colour, trimmed. Absent when the card has none |
| `[穿衣倾向]` | One line for each of `art_metadata.fear_cold: true` (`怕冷`), `fear_heat: true` (`怕热`), `decorum` (`爱体面` for `"love"`, `不在乎体面` for `"dislike"`) and `underwear` (`爱穿好看的内衣` for `"love"`, `不爱穿内衣` for `"dislike"`), in that order; with `no_underwear` among her worlds the `underwear` line is left out. Absent when none of them says anything; a card without them sends the payload as it was |
| `[世界规则]` | The clothing lines of her worlds ([world rules](life-events-needs.md#world-rules)): `这个世界没有人穿内衣` for `no_underwear`, `这个世界的人只穿内衣、泳装、浴袍、浴巾或性感睡衣，不穿外衣` for `no_outerwear`, `这个世界的衣服只有树叶做的` for `leaf_clothes`, and `她生活在大自然里：穿着耐用、方便干活，跟着天气和时令走` for a place of the nature class or the `nature` premise. Several are joined with `；` in the card's order, the nature line once however many of its members the card names. Absent when no world of hers has a line; a card without one sends the payload as it was |
| `[衣柜]` | Her clothing items, as `[你的衣柜]` lists them: the card's `wardrobe` merged with the instance's rows |
| `[上次穿着]` | Her stored outfit inside the window (below), whoever dressed her, and the minutes since, as `{clothing}（{n} 分钟前）`; `（无）` when the stored slot is empty |
| `[对方想让她换上]` | Only on the picture of an accepted `ask_wear`: the style's words, a custom name quoted 「{name}」; `她最喜欢的那身衣服` for `favorite`; `她自己挑的一身` without a style; `上空：上身什么都不穿，下半身保持 [上次穿着] 的样子` for `topless`. Absent on every other picture |
| `[此刻状态]` | The composer's own section, as sent; absent when the composer's is. After the turn that starts it, [the cooldown of a together action](life-events-needs.md#the-cooldown-of-a-together-action) is not in it |
| `[此刻所在]` | The composer's own section, as sent: where the [scene director](#taskspde_scene--the-scene-director-opt-in) placed her this turn; absent when the composer's is |
| `[刚才所在]` | The composer's own section, as sent: the place carried from before, on a picture whose turn has no scene from the director; absent when the composer's is |
| `[此刻时间]` | Her local date, weekday and time, on the clock `[now]` uses for her: `2026-11-28（周六）21:05，晚上`. It ends with the same part of the day as the composer's `[此刻时段]` (below) |
| `[最近场景]` | The composer's own section, as sent; `（无）` on the picture of an accepted `ask_wear`, as the composer's is |
| `[对方最新消息]` | The composer's own section, as sent |

Neither her bodily state nor a group picture's second person is in it. The shipped example prompt has a line for `[对方想让她换上]`: dress her in it, in her own way, and for 上空 take off only the top and keep the lower half of `[上次穿着]`. A custom `filter_prompt` should carry one too; without it the steward still receives the section, but is told nothing about it. It has a line for `[幸运色]` too: she favours that colour, so a garment or an accessory takes it when it suits, not every time. And one for `[穿衣倾向]`: one who fears the cold often adds a coat or a jacket over her clothes; one who fears the heat favours light, cool clothes; one who fears both wears light under a coat, or nothing under it; one who loves decorum favours formal, proper dress whatever the occasion, and one who does not care dresses casually and comfortably; one who loves pretty underwear picks something fine and pretty for the layer next to her skin too, and one who does not like underwear goes without it when she can. A custom `filter_prompt` should carry a line for it; without one the steward still receives the section. And one for `[世界规则]`: it is what her world lays down about dress and comes first, so what it rules out is not worn even when `[穿搭设定]`, `[衣柜]` or `[上次穿着]` has it (`有 [世界规则] 时,那是她所在的世界对穿着的规定,先照它来:它不让穿的不穿,哪怕 [穿搭设定]、[衣柜] 或 [上次穿着] 里有;`). A custom `filter_prompt` should carry that line too, and name the section among its inputs. The example also dresses her for `[此刻所在]`, or `[刚才所在]` when there is no `[此刻所在]`, together with `[此刻状态]` and `[此刻时间]`; a custom `filter_prompt` should name `[刚才所在]` too.

**Her stored outfit.** What she last wore is one value per persona instance, in `engine.chat_scene_state`, kept across sessions: the clothing slot of the last picture that stored one, as the composer was sent it, who dressed her and the `wear` of that picture. Every picture the chat pipeline draws (a 1:1 turn's, a group turn's, an event message's) passes the picture entrance, and the table below says whether it writes; a write sits beside its audit row, with the same values:

| the picture | her stored outfit |
|---|---|
| carries `wear` (an accepted `ask_wear`, or an outfit kept into the water) | replaced by its slot as sent, even when empty |
| an accepted `ask_wear_accessory` over her stored outfit | replaced by the line with the accessory |
| dressed by the steward | replaced |
| dressed by the turn's own clothing (a named `outfit`, an accepted `strip` or `ask_strip`, a `strip` event, and, with the steward off, the judge's or the group director's `clothing`) | replaced |
| starts a together action that is [a cooldown](life-events-needs.md#the-cooldown-of-a-together-action), whoever dressed her | replaced by the line as shown: the half undress of an `fkk`, the coat and a torn fight included |
| dressed by the engine otherwise, without `wear` (sex, an `asleep_together` with `fkk`, `unclothed`) | left as it is |
| takes the line the engine stored, nothing else having dressed her | left as it is, at its own age |
| an empty slot and no `wear` | left as it is |

What a together action puts her in is her outfit from then on: the engine dresses her once, on the turn that starts it, and that picture stores the line ([the line is stored](life-events-needs.md#the-line-is-stored)). What she wears for sex, or for falling asleep together with `fkk`, sits over her outfit and does not replace it: the engine works it out again on each turn from the event under way, and it stops when the event does. An outfit that has `wear` keeps it when the steward's answer is the stored line unchanged; another answer drops it. A stored coat line reads 什么都没穿 once she has accepted a `strip` or an `ask_strip` since the turn that wrote it. A write lands only while the instance's own 1:1 session is live (a group picture checks the speaker's, which an archive of the relationship ends) and no later turn has written the outfit; a failed or stalled write is logged as a warning and the picture goes on. The image-edit endpoint and the standalone compose endpoint write nothing. Each entrance reads the outfit once, at its start (a 1:1 turn, each group speaker, each message she sends on her own), with its age at the turn's moment: the `sent_at` of the user message the turn answers, or the present on a message that answers none (an event message, a greeting). An outfit written by this turn or a later one reads as absent, so a turn never reads its own picture, and a turn the async queue runs after a later message of its session reads none once that later turn has written one. `[上次穿着]` shows the outfit whoever dressed her when it was written no more than 45 minutes before the turn's moment, 45 minutes included; whether she still wears it is the steward's judgment. An outfit whose slot was empty (an accepted ask that left her clothing to the composer) reads as `（无）`, and nothing is carried from it. Past the window there is no last clothing and the steward dresses her afresh. A failed read is logged as a warning and reads as nothing stored. The window is a fixed 45 minutes. Archiving the relationship deletes the row, and so does erasing the user.

**Her last picture.** Two reads name one particular picture and take it from `engine.chat_images_events`, not from the stored outfit: an accepted `topless`'s line, and what a wet together event outside the naturism and passion groups, sunbathing or a sauna keeps on her, on the turn that starts it. Each reads the newest row of the persona instance, in any session and from any `source`, created in the 45 minutes up to its moment and strictly before it, whose `inputs.clothing` is not empty or which has `inputs.wear`; a picture taken for an event counts. The `topless` line reads at the turn's moment; the wet together event reads at the user message that placed it, with no fallback to the present, for what she keeps on into the water ([when she changed first](life-events-needs.md#when-she-changed-first)). A failed read is logged as a warning and reads as no row.

**The carried line.** The outfit line inside `[character_state]` (`- 此刻的穿着：…`) is filled by the first of: on a 1:1 chat turn, the engine's clothing as the picture takes it in step 1 above (an accepted `ask_wear`'s swimsuit, towel, `leaf` or `foam`, or, with the steward off, its line; her clothing in a passion act; what the water or naturism gives her, or what she kept on into the water, on the turn that starts the action), worked out on every such reply turn, whether it draws or not; the turn's own clothing (a named `outfit`, an accepted `strip` or `ask_strip`, and, with the steward off, a group director's `clothing`; on an event message, the event's `outfit` or a `strip` event's line); on a 1:1 turn that answers with text and a picture, the steward's answer for that picture, when it came inside the wait (**when it is asked**, above); on a 1:1 turn that accepts an `ask_wear`, with the steward on, the ask's line; her stored outfit, when it has `wear` (the picture of an accepted `ask_wear`, or one that kept its outfit into the water) or the engine wrote it (the picture that started a together action), with the steward on or off, or, with the steward on, when the steward dressed it; nothing, no line. A source that is set but blank writes no line and carries nothing. Only those outfits are carried: when her stored outfit was dressed by the turn's own clothing, nothing is. A stored outfit whose slot was empty carries nothing. On the turn that accepts an `ask_wear` the stored outfit is not carried, so a reply that has neither the steward's answer nor words for the new outfit names none ([asking her to change](life-events-needs.md#asking-her-to-change)). On a 1:1 turn that accepts an `ask_wear_accessory`, her stored outfit inside the window, whoever dressed her, comes right after the engine's clothing, and the accessory's words follow whichever line wins ([asking her to put something on](life-events-needs.md#asking-her-to-put-something-on)). A group speaker's reply and an event message's text take no engine clothing: their line is the turn's own clothing or the stored outfit, while their picture wears the engine's line. The one exception is `unclothed`, where every reply prompt with the outfit line, theirs included, reads 什么都没穿; in `battle_maidens` the turn that starts a fight or a spar tears the line its reply shows, as it tears the picture's ([her world](life-events-needs.md#her-world)); and while her `doing_makeup` or `changing_clothes` is the foreground, the line every reply shows is half undone, as the picture's is, makeup aside for a persona whose `decorum` is `"love"`. A reply prompt with no clothing of its own reads the stored outfit whether the steward is on or off. The line keeps the wording and the place a group director's `clothing` gives it, and says nothing of the picture or the time. Every reply prompt that has the outfit line reads it — a 1:1 turn's in any tone, a group speaker's, and every message she sends on her own, an event message included — except the text reply sent with an edited picture; the judge's and the director's contexts do not. On the turn the steward is called, the reply reads the outfit stored before the turn, or no line: the steward's answer of that turn reaches only the picture. On a turn with nothing carried, her words and the picture beside them may not agree on her clothes. A new picture that stores an outfit replaces it and starts a new window; nothing else renews it. The carried outfit is never the turn's own clothing, so it does not count as dressing her at the picture entrance, and a second picture inside the window asks the steward again. With the steward off, the judge fills the outfit line on a turn where it writes `clothing`, and only an outfit with `wear`, or one the engine wrote, is carried otherwise.

The [image-edit endpoint](#taskschat_image_edit_compose--image-edit-composer-optional) neither asks the steward nor changes the carried outfit: its text reply has no outfit line, and an edited picture records no clothing. The standalone compose endpoint does not ask it either.

**The card keys.** `art_metadata.clothing` ([character card 2.0](eros-character/eros-character-v2.0.md)) is read only here, as `[穿搭设定]`. It reaches no other prompt — not the reply, the judge or the composer — and without the steward it has no effect. `art_metadata.lucky_color` is read here, as `[幸运色]`, and by the reply prompt of a 1:1 turn, a group speaker and a message she sends on her own, which says it after her identity (`你的幸运色是{lucky_color}。`); the voice prompt, the judge and the composer do not read it. `art_metadata.fear_cold`, `fear_heat`, `decorum` and `underwear` are read here, as `[穿衣倾向]`, and by the same reply prompts, each as a sentence after her identity ([the trait sentences](eros-character/eros-character-v2.0.md#the-trait-sentences)); with `no_underwear` among her worlds neither reads `underwear`. Without the steward they do not dress her: a dressed picture shows none of them. `fear_cold` also keeps a coat on her where the engine has her naked on dry land ([the coat](life-events-needs.md#the-coat)); that is the engine's line, and the steward is not asked. `art_metadata.setting` is read here for `[世界规则]`: the steward is told nothing else of her world, and a world without a clothing line sends no section. A stored outfit and the card's own `clothing` text are sent as they are, whatever the line says. A place of the nature class, or the `nature` premise, also adds one sentence to the same reply prompts, the last of her trait sentences (`你靠土地和时令过日子，看重实在的东西：收成、手艺、身边的人。`); the voice prompt carries no trait sentence.

**Audit.** Each answered attempt is a row in `engine.llm_generations` under the task name `pde_wardrobe`. The picture's `chat_images_events` row records who dressed her as `inputs.clothing_source`, with the steward on or off, the style of an accepted `ask_wear` or of an outfit kept into the water as `inputs.wear`, the accessory of an accepted `ask_wear_accessory` as `inputs.accessory`, and the steward's call as `inputs.wardrobe`, its `[对方想让她换上]` as `inputs.wardrobe.asked`, its `[幸运色]` as `inputs.wardrobe.lucky_color`, and its `[穿衣倾向]` as `inputs.wardrobe.fear_cold` (`true`), `inputs.wardrobe.fear_heat` (`true`), `inputs.wardrobe.decorum` and `inputs.wardrobe.underwear` (each `"love"` or `"dislike"`), each only when its line was sent, its `[世界规则]` as `inputs.wardrobe.world_rules`, only when the payload has the section, and `inputs.wardrobe.reply` (`true`) when the steward's conclusion was on the facts that turn's reply was built from, absent otherwise ([LLM audit](llm-audit.md#enginechat_images_events)); with the row's other inputs it holds the steward's whole request. The steward's failed attempts join the picture's `llm_attempts` / `gateway_errors` under `task = "pde_wardrobe"`. The steward writes nothing to the raw-prompt log; the carried line is part of the reply prompt and is logged with it. The task name is one of the engine's known task names, so a [`[[providers.<name>.body]]`](#providersnamebody--custom-body-parameters) rule that names it draws no unknown-task warning.

The shipped example block is commented out in `examples/model_config.d/decision.toml` and `examples/model_config.toml`, after `pde_decision`. Call site: `crates/eros-engine-server/src/pipeline/wardrobe.rs::dress`, reached from `build_delegated_image_prompt_for` in `pipeline/stream.rs`.

### `[tasks.pde_scene]` — the scene director (opt-in)

The scene director is a task before the reply whose one answer is where the character is in this turn. In the turn it is called, its answer goes to the reply prompt, the image composer and the wardrobe steward, so her words and her picture agree on the place. The turn's scene is stored as her place before the turn's `final` frame, the [scene secretary](#tasksscene_extraction--the-scene-secretary-opt-in) replaces it after the turn with where she ended up, and the next turn's director reads the stored place. Without the director the engine holds no place of its own: each reader guesses it from the events under way and the conversation.

- **On** when the block is present and its `filter_prompt` is a plain string that is not blank. There is no built-in prompt: an absent or blank `filter_prompt` leaves the director off, with no warning. It depends on no other task, the judge, the composer and the secretary included; without the secretary its last place is the scene it gave an earlier turn.
- **Fields** as on the wardrobe steward: `model`, `fallback`, `retry_depth` (default `1`; `fallback` is cut to that many), `temperature`, `max_tokens`, the sampling knobs, `filter_prompt` and `timeout_secs` (default `15`). No tiers.
- **The call.** System message: the `filter_prompt`. User message: the payload below. One attempt per model down `[model] + fallback`; a model error, or an answer that does not parse, moves to the next model. One deadline of `timeout_secs`, from the call's start, covers the whole chain; at the deadline the chain ends. The stored place is read before the call starts.
- **The answer** is a JSON object with two string fields, read leniently from prose around it: `now`, where she is and what she is doing as this turn begins, and `after`, where she is and what she is doing if the user's action is accepted. The shipped example prompt asks for it on every action that invites her to do something together, the place unchanged included, and on any other action only when accepting it moves her. Each is sanitized as the steward's answer is. An answer whose `now` is empty is no answer, and the chain moves on; an empty or absent `after` is simply none.
- **The turn's scene** is `after` when the response in effect for the turn's action is `accept` and `after` is not empty; otherwise `now`. A refusal a rule decided before the judge is already in the payload (`[用户动作]` below), so `after` is normally empty then. One turn has no scene even with an answer: a turn that **starts a together event** and gets no `after`. The accepted together action places an event that is not the one running, as an incident or as a cooldown: nothing is running, or it is of another kind, or of the same kind with other words (a `custom_together`'s text, a `sex_together`'s act, a dance's style). So `now` is where she was before the action. The reply carries it as `刚才所在`; the composer and the steward get neither `[此刻所在]` nor `[刚才所在]`; nothing is stored as her place; and the secretary's `[本轮场景]` is `（无）`. The action already running sent again continues its event and keeps `now`.
- **Fail-open.** A chain that ends without an answer, or reaches its deadline, leaves the turn with no scene: the reply, the composer and the steward carry the stored place instead when it is inside its window (below), and the composer and the steward get no `[此刻所在]`. On a turn that starts a together event only the reply carries it: that place is from before the action as well. The turn is never blocked.

**When it runs.** On a 1:1 chat turn that answers a user message, outside a date's session, from the stream or the async send route. Not on a group turn, a voice turn, a message she sends on her own, the image-edit endpoint or the standalone compose endpoint. It starts once the rule-decided outcomes of the turn's action are known (the rule-outs, the period roll, the habit roll, the taste roll, the goodwill roll), whether or not the judge is asked on that turn, and runs beside the judge when it is; it is joined once the turn's plan is settled, before the reply prompt is built or the picture is started. On a turn that asks no judge the reply waits for it, up to its deadline. A turn the score roll leaves unanswered starts none. A turn that ends without a reply or a picture (a ghost, an error) drops the call, which cancels it, and no row is written for it.

**What it reads.** The user message holds these sections, in this order, each written as the composer's payload writes its own (`[label]`, a newline, the body, a blank line):

| Section | Body |
|---|---|
| `[角色]` | Her name, gender and age as the judge's `[角色人格]` head line gives them, then her world: `{name}，{gender}，{age}岁；世界：现代` (or `世界：奇幻`, or the words of another of the eighty-four worlds, listed in [her world](life-events-needs.md#her-world)). A card of several worlds names them all in the card's order after one `世界：`, joined by ` + `: `世界：酒池肉林的商朝 + 没有衣服存在的纪元` ([several worlds](life-events-needs.md#several-worlds)). A part the card lacks is left out, and the world appears only for an `art_metadata.setting` that is one of the eighty-four words, or an array with at least one of them. The line is all the scene tasks read of her world: a place written in the card's `backstory` does not reach them |
| `[上次所在]` | The stored place (below) and its age: `{scene}（{n} 分钟前）` in whole minutes under an hour, `（{n} 小时前）` in whole hours, rounded, under 48 hours, `（{n} 天前）` in whole days, rounded, from there; `（无）` when there is none. There is no cut-off here: an old place reads as old |
| `[此刻状态]` | The events under way as the turn starts, worded as the composer's `[此刻状态]`, and the running [cooldown](life-events-needs.md#the-cooldown-of-a-together-action) of an outdoor, thrill or passion kind or of a `free_diving_together`, worded the same way; absent when none is |
| `[刚才]` | The reply prompt's `刚才` text; absent when the reply has none |
| `[此刻时间]` | Her local date, weekday and time, as the steward's `[此刻时间]` |
| `[用户动作]` | What the judge's `[用户动作]` line says, with an outcome a rule already decided (`，这次你会答应`, or a refusal: `，这次你不会答应`, `，这次你不会让对方这样做` for a `strip`, `，这次你不会收下` for a give); absent on a turn with no action |
| `[最近对话]` | The recent conversation, the transcript the judge reads, an earlier picture with its caption; `（无）` when empty |
| `[用户最新消息]` | The user's message; `（无）` when empty |

**Where the turn's scene goes.** Into the turn it was called for:

- **The reply prompt**, as `- 此刻所在：{scene}` under `[now]`, the first of the event lines, before `正在经历`, in every tone. The event lines stay; the director has seen the events, and its line is written to agree with them. A turn that sends only a picture has no reply prompt.
- **The [image composer](#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns)**, as `[此刻所在]`.
- **The wardrobe steward**, as the same section ([above](#taskspde_wardrobe--the-wardrobe-steward-opt-in)).

Beyond these it reaches only the secretary's `[本轮场景]`, the director's own row and the stored place (below): not the judge, the input or output filter, the affinity evaluation, the scan or the views reader. The stored place does not reach them either.

**The carried line.** While the director is on, a reply prompt with no scene from the director carries the stored place instead, as `- 刚才所在：{scene}` in the same place, when it was written no more than 45 minutes before the turn's moment, 45 minutes included. It says where she was, not where she is; the reply connects it to whatever started since. It applies to every message she sends on her own (an opening, an event message, a life choice, a cold-war message, a check-in) and to a 1:1 chat turn whose director gave no answer. The picture of such a 1:1 turn, and an event message's picture when its text carries the line, give the composer and the steward the same place as `[刚才所在]` ([the composer](#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns)). A turn that starts a together event differs in two ways (the turn's scene, above): when its director answers without an `after`, the line carries that answer's `now`, whatever the stored place and its age; and its picture gets no `[刚才所在]`, with or without an answer. A group speaker's reply, a date turn and the text sent with an edited picture carry neither line, and their pictures get no `[刚才所在]`. The window is the wardrobe steward's 45 minutes and is not configurable. The event draw does not read the place: an event drawn while the stored place says she is at the office tells its event with `刚才所在` beside it, and the next turn's director settles the scene.

**The stored place.** Where she is is one value per persona instance, in `engine.chat_scene_state`, kept across sessions. It is written at two points, each under the turn's stamp, the `sent_at` of the user message the turn answers: the turn's scene, once her reply exists and before the `final` frame (on a turn that sends only a picture, before its `final` frame), awaited and bounded by `AUDIT_WRITE_TIMEOUT`; and the secretary's answer with a place, in the transaction that appends its row, which replaces the turn's own scene. A write lands only while the instance's 1:1 session is live and no later turn has written the place. A turn that has no scene or ends without her message (a ghost, an error) writes nothing, and neither does a secretary answer of `（无）` or a chain without an answer. A failed or stalled write is logged as a warning and the turn goes on. One query at the turn's start, before the director is started, reads the place and its age at the turn's moment for both tasks' `[上次所在]` and the carried line; the turn's moment is the `sent_at` of the user message the turn answers, or the present for a message she sends on her own. A place written by this turn or a later one reads as absent, so a turn never reads its own scene, and a turn the async queue runs after a later message of its session reads none once that later turn has written one. When the secretary of one turn has not finished as the next turn starts, that turn reads the scene the director gave the turn before, or, when it gave none, the place before that. A failed read is logged as a warning and reads as no place. Archiving the relationship deletes the row, and so does erasing the user.

`[character_state]` says nothing of where she is, with the director on or off: her place reaches a reply only in the lines above.

**Cost and latency.** One call on every 1:1 chat turn outside a date that gets past the ghosts settled before it (the offline ghost, the goodwill ghost and the score roll, which start none), one more per model when an attempt fails and the chain moves on. A turn that ends without a reply later than that has started its call, and cancels it. On a turn that asks the judge it adds latency only when it outlasts the judge.

**Audit.** Each answered attempt is a row in `engine.llm_generations` under the task name `pde_scene`; a call dropped after an attempt answered leaves that row and no scene row. Each call a turn joins is a row in `engine.chat_scene_events` with `role = 'director'`: the request's sections, `now`, `after`, how the answer was used, and the call's failed attempts ([LLM audit](llm-audit.md#scene-director-and-secretary)). The failed attempts also reach the turn's `final` frame under `task = "pde_scene"`, after the judge's. The picture's `chat_images_events` row records the composer's `[此刻所在]` as `inputs.place` and its `[刚才所在]` as `inputs.last_place`. The director writes nothing to the raw-prompt log; the reply prompt's line is logged with the reply prompt. The task name is one of the engine's known task names.

The shipped example block is commented out in `examples/model_config.d/decision.toml` and `examples/model_config.toml`, after `pde_wardrobe`. Call site: `crates/eros-engine-server/src/pipeline/scene.rs::direct`, started from `run_stream_with` in `pipeline/stream.rs`.

### `[tasks.scene_extraction]` — the scene secretary (opt-in)

The scene secretary is a task beside the affinity evaluation, after the reply: it writes down where the character is now that the turn is over. Its answer replaces the turn's scene as her [stored place](#taskspde_scene--the-scene-director-opt-in), which the scene director reads as `[上次所在]` and reply prompts without a director's scene carry as `刚才所在`.

- **On** when the block is present and its `filter_prompt` is a plain string that is not blank; there is no built-in prompt. It does not depend on the director: alone, it writes its rows and stores its place, and only its own next call reads the place, as `[上次所在]`; no reply prompt does, so a deployment can turn it on first and look at what it writes.
- **Fields** as on the director: `model`, `fallback`, `retry_depth` (default `1`; `fallback` is cut to that many), `temperature`, `max_tokens`, the sampling knobs, `filter_prompt` and `timeout_secs` (default `30`). No tiers.
- **When it runs.** In the chat turn's post-processing, beside the affinity evaluation, after a 1:1 chat turn outside a date's session that produced a reply or a picture. Not after a group turn, a message she sends on her own or the image-edit endpoint's turn. Like the rest of post-processing it does not start once the session is archived or the user erased, and its row is written only while the session is still live: a session archived, or a user erased, while its chain ran gets no note.
- **The call.** System message: the `filter_prompt`. User message: the payload below. One attempt per model down `[model] + fallback`, each under `timeout_secs`; a model error, a timeout or an answer that is empty, or only full stops (`。` or `.`), once sanitized moves to the next model.
- **The answer** is plain text, one line saying where she is and what she is doing, no JSON, sanitized as the steward's answer is. A chain that ends without one writes its row with no scene, and the stored place stays as it is.
- **Nothing to note.** An answer that is exactly `（无）` or `(无)`, with or without closing full stops (`。` or `.`), says there is nothing to note. It is an answer: no further model is called, and the row is `ok` with an empty `scene`. It stores no place, so the stored place stays as it is, at its own age. The shipped example tells the model to answer `（无）` when it cannot tell where she is; a prompt that has it write a word such as `不确定` instead gets that word stored and carried as her place.

**What it reads.** The same layout as the director's:

| Section | Body |
|---|---|
| `[角色]` | As the director's |
| `[上次所在]` | As the director's, read at the same moment: where the turn began |
| `[本轮场景]` | The turn's scene from the director; `（无）` when the director is off or gave none |
| `[此刻状态]` | The events under way after the turn, and the running cooldown of a kind the director is told of; the kind the turn itself placed is in it whatever its group; absent when none is |
| `[此刻时间]` | Her local date, weekday and time, as the director's |
| `[用户消息]` | The user's message with its action marker, as the affinity evaluation reads it, led by the preamble of a picture the user sent, as the composer's `[对方最新消息]` is (below) |
| `[她的回复]` | Her reply, its messages joined by a newline; on a turn that sent only a picture, the picture's caption |

**Cost.** One call per such turn, one more per model when an attempt fails, off the reply path.

**Audit.** Each answered attempt is a row in `engine.llm_generations` under the task name `scene_extraction`. Each call is a row in `engine.chat_scene_events` with `role = 'secretary'`, written when its chain ends and its session is still live ([LLM audit](llm-audit.md#scene-director-and-secretary)), and an answer with a place is stored in the same transaction; its failed attempts are kept on that row only and reach no frame, since the turn is over. The task name is one of the engine's known task names.

The shipped example block is commented out in `examples/model_config.d/affinity.toml` and `examples/model_config.toml`, after `affinity_evaluation`. Call site: `crates/eros-engine-server/src/pipeline/scene.rs::note`, from `pipeline::post_process::run_with`.

### `[tasks.event_script]` — the event scriptwriter (opt-in)

When a life event starts, the scriptwriter writes one script for it: a premise and up to eight beats. What a script does, which events can have one and when it is written are in [life events and needs](life-events-needs.md#the-script-of-an-event).

```toml
[tasks.event_script]
model = "deepseek/deepseek-v4-flash-0731"
temperature = 0.8
max_tokens = 600

[tasks.event_script.groups.daily]
kinds = ["temp_work", "reading", "admiring_scenery"]
filter_prompt = """…"""

[tasks.event_script.groups.intimate]
kinds = ["sudden_desire", "having_sex_together"]
model = "x-ai/grok-4.3"
temperature = 1.1
filter_prompt = """…"""
```

**Groups.** A group lists the kinds it writes for, and a kind in no group gets no script. The task is off without a group; the task block alone calls nothing. A group can set `model`, `fallback` (or `model_preset`), `retry_depth`, `filter_prompt`, `temperature`, `max_tokens`, `top_p`, `frequency_penalty`, `presence_penalty` and `repetition_penalty`; what it leaves out is the task block's. `retry_depth` defaults to `1`. `timeout_secs` is the task's (default 60) and covers the whole chain. A provider [body rule](#providersnamebody--custom-body-parameters) addresses every group by the one task name, `event_script`.

**The engine refuses to boot** on a kind it does not know, a kind in two groups, a kind that can have no script (a together action's cooldown, `on_a_date`, `period`, `period_scare`, `taking_space`, `fell_out`), a kind that is offline for every persona, a group without `kinds`, a group left with a blank `filter_prompt`, a `filter_prompt` with variants, and a `groups` table under any other task.

**What it reads.** The system message is the group's `filter_prompt`. The user message has these sections, in this order; an empty one is left out:

| Section | Content |
|---|---|
| `[角色人格]` | As the judge's |
| `[世界]` | The world on her card |
| `[亲密度]`, `[关系]` | As the judge's: tiers and status, never raw scores |
| `[记忆]` | What a reply would recall for the event's label and the user's latest message, within the request's `memory_scope`, and the relationship's three latest episodes |
| `[界限]` | What the user told her not to do or bring up |
| `[最近对话]` | The reply's history, ending with her words that started the event |
| `[事件]` | The kind's label, how long it lasts, the background under way, and whether the user is with her |
| `[此刻]` | Her clock |

**What it answers.** JSON: `{"premise": "…", "beats": ["…"]}`. The first JSON object in the answer is read, so a code fence or a sentence around it does no harm. `premise` is required and `beats` can be empty; beats after the eighth are dropped. Anything else counts as a failed attempt, and the next model is tried. The prompt should ask for facts, with `你` for her and `对方` for the user: a beat is given to her as the stage cue of the message that speaks it.

**Cost.** One call per scripted event, one more per model when an attempt fails, off the reply path.

**Audit.** Each answered attempt is a row in `engine.llm_generations` under the task name `event_script`. The call is one row in [`engine.persona_event_scripts`](llm-audit.md#event-scripts).

The shipped example block is commented out in `examples/model_config.d/affinity.toml` and `examples/model_config.toml`. Call sites: `crates/eros-engine-server/src/pipeline/event_script.rs::start`, from `pipeline::proactive` and `pipeline::stream`.

### `[tasks.chat_reaction]` — she reacts to the user's message (opt-in)

After a 1:1 chat turn she answered, she may tap one emoji onto the message the user just sent, as the user can tap one onto hers ([the reaction routes](api-reference.md#put-v2compsessionsession_idmessagemessage_idreaction)). After a group turn the seated members may ([in a group](#in-a-group), below); the rest of this section is the 1:1 turn. It is a task beside the affinity evaluation, after the reply: it never delays or fails a turn. The engine decides how often, with a dice; the model decides which emoji, or none.

- **On** when the block is present and its `filter_prompt` is a plain string that is not blank; there is no built-in prompt. It depends on no other task.
- **Fields**: `model`, `fallback`, `retry_depth` (default `1`; `fallback` is cut to that many), `temperature`, `max_tokens`, the sampling knobs, `filter_prompt`, `probability` and `timeout_secs` (default `15`). No tiers.
- **`probability`** (optional, default `0.25`), read on this block only: the chance that a turn which can carry a reaction asks the model. The draw is uniform and a hit is a draw strictly below the value, so `0.0` never asks and `1.0` always does. A miss calls nothing and writes nothing. A value outside `[0.0, 1.0]` refuses boot, with or without a `filter_prompt`.
- **When it runs.** In the chat turn's post-processing, beside the affinity evaluation, after a 1:1 chat turn, a [date](activities.md)'s included, on the streamed route or the async queue, that she answered with a reply or a picture and whose user line is not blank. Not after a ghost turn or an out-of-character product answer, which never reach post-processing, nor after a voice turn, a message she sends on her own or the image-edit endpoint's turn. Like the rest of post-processing it does not start once the session is archived or the user erased.
- **The call.** System message: the `filter_prompt`. User message: the payload below. One attempt per model down `[model] + fallback`, each under `timeout_secs`. Only a model error or a timeout moves to the next model: an answer that came back is final, whatever it says.
- **The answer** is JSON `{"emoji": "…"}`; code fences and prose around the object are tolerated. The emoji is checked as a user's is: exactly one standard emoji, inside `CHAT_REACTION_EMOJI` when the deployment sets it, stored fully qualified. A blank emoji, one that fails the check, or an answer with no such object is no reaction, and no further model is asked.
- **The write.** Her reaction is the user row's `reaction` and `reacted_at`, the two columns her own rows use for the user's. It is written only on a `role = 'user'` row that carries none, so a user message gets at most one and it is never replaced, and only while the session is live: a session archived, or a user erased, while the call ran gets none. `reacted_at` is the moment of the write.

**What it reads.**

| Section | Body |
|---|---|
| `[角色人格]` | The judge's persona block of that name: her name, gender, age and MBTI, then her speech style, verbal tics and tip personality; left out when the card has none of them |
| `[最近对话]` | The judge's transcript: the eight rows before the user's message; `（无）` when empty |
| `[对方这条消息]` | The user's line as the scene secretary's `[用户消息]` has it: the text with its action marker, led by the preamble of a picture the user sent |
| `[她的回复]` | Her reply, its messages joined by a newline; on a turn that sent only a picture, the picture's caption |
| `[可用表情]` | The `CHAT_REACTION_EMOJI` bases in the deployment's order, separated by spaces; absent when every emoji is allowed |

**What she knows afterwards.** The `[reactions]` section of the next text reply lists her reactions with the user's, oldest first:

```
[reactions]
你说的「今晚想吃什么…」，对方回了 ❤️
对方说的「我升职了…」，你回了 🎉
```

A reaction of hers is read once, by the turn after the one it answered: the section's window runs from the previous user message to the current one, and hers is stamped after the message it sits on. The quote is the user row's text, cut as her own lines are. A row without text reads `对方发的图片，你回了 {emoji}` when the user sent a picture and `对方的动作，你回了 {emoji}` when the row is only an action. Nothing else reads her reaction: not the affinity evaluation, the judge, or any extraction, and it moves no affinity.

**What a client sees.** The history routes return it as the user row's `reaction` ([history](api-reference.md#get-compchatsession_idhistorylimit20offset0)). No frame carries it: the call ends after the turn's `final`. The reaction routes do not touch it; `PUT` and `DELETE` answer `409` on a user row.

#### In a group

A group turn runs the same task on the same block: one `filter_prompt` and one `probability` serve 1:1 and groups, and there is no group key ([group-chat.md](group-chat.md#reactions)).

- **When.** In the group turn's post-processing, so after a turn at least one member answered, except a [join turn](group-chat.md#a-join-turn) with blank `content`. Every member seated for the turn draws once against `probability`, whether or not she spoke; with more than seven seated, seven drawn at random do. The seats are the turn's snapshot.
- **The call.** One per member that hit, with that member's `[角色人格]`, under the rules above for the attempt chain and the answer. The calls run together, and one that fails takes nothing from the others.
- **What it reads.** `[最近对话]` is the eight group rows before the user's, worded as [the director's transcript](group-chat.md#the-director) is: each line under its speaker's name, the user's under `用户`. `[对方这条消息]` is the user's text. `[她的回复]` is her messages of this turn joined by a newline, a picture with no text read as `（发了一张照片）`; `（无）` when she did not speak. `[群友的回复]`, a section only a group call has, is the other members' messages of this turn in the order spoken, one `{name}：{text}` line each; absent when there is none.
- **The write.** One row in `engine.chat_message_reactions` per reaction (the message, the member's 1:1 session, the emoji, the moment of the write), never the user row's two columns. Only on a `role = 'user'` row of the group, only while the group and the member's own session are live, and once per member and message: a second one is not written.
- **Afterwards.** Every speaker of the next group turn reads them once, in `[reactions]`: `对方说的「…」，你回了 {emoji}` for her own, `对方说的「…」，{name}回了 {emoji}` for another member's, `某位群友回了` for a member whose session is gone. The director does not read them.
- **What a client sees.** The history routes return them as the user row's `reactions`, an array of `{member_session_id, emoji, reacted_at}` ([history](api-reference.md#get-compchatsession_idhistorylimit20offset0)).
- **Audit.** Each answered call is an `engine.llm_generations` row under the task name `chat_reaction`, with the group session's id.

**Cost.** At most one call per such 1:1 turn, and at most one per seated member of a group turn, never more than seven, on a hit only; one more per model when an attempt fails in transport. At `probability = 0.25` a group of seven or more averages 1.75 calls a message. Off the reply path.

**Audit.** Each answered call is a row in `engine.llm_generations` under the task name `chat_reaction`. There is no event table: her 1:1 reactions are the user rows that carry one, and a group's are the rows of `engine.chat_message_reactions`. The task name is one of the engine's known task names.

The shipped example block is commented out in `examples/model_config.d/affinity.toml` and `examples/model_config.toml`, after `scene_extraction`. Its prompt tells the model to answer `{"emoji":""}` when the message is not worth one or her reply has already said it, and names the two things a group call adds: `[群友的回复]`, and a `[她的回复]` of `（无）` when she did not speak. Call sites: `crates/eros-engine-server/src/pipeline/reaction.rs::react`, from `pipeline::post_process::run_with`, and `::react_in_group`, from `pipeline::post_process::run_group`.

### `[tasks.chat_image_prompt_compose]` — image-prompt composer (required for image turns)

The judge writes no image-prompt seed: of a picture it decides only whether
there is one, whether it comes alone or with her words, and its reference and
aspect-ratio inputs. Producing the actual image prompt is entirely this task's job: when an
image action is decided, the engine runs the composer **after** the decision
and **before** generation, feeding it the persona appearance, the current
outfit, the bodily state, what she is doing while an event is live, where she is when the scene director placed her or where she was a short while ago when it did not, the partner's gender when she is doing it with them, the recent scene, the partner's latest message, the chosen style, and
the target aspect ratio. The composer **generates** the prompt from that context — it does not
expand a seed.

**This task is now REQUIRED for image turns.** Without
`[tasks.chat_image_prompt_compose]` configured, the engine has no way to
produce an image prompt at all: no picture is possible, and the judge is not asked
for one (its context reads `本轮可发图=否`). Configure this block to make image turns possible.

**Wire contract.** The composer must reply with JSON carrying exactly two
fields:

```json
{"prompt": "<image-generation prompt>", "caption": "<one short line>"}
```

`prompt` is the image subject the engine uses for generation. `caption` is a
short, natural-language line describing the picture — it is what gets
persisted to `metadata.image.caption` and is the only thing the chat history
and the judge transcript ever read back; the long `prompt` is never injected
into either. The composer does not read its earlier captions: its own
`[最近场景]` is the same conversation with an earlier picture of hers as
`（发送了一张图片）`, on a 1:1 chat turn and on an event message's picture,
and the wardrobe steward's is the same. A reply that fails to parse as JSON (or as a JSON block embedded
in prose) is used **as the prompt, with no caption** — so an old EXPAND-era
`filter_prompt`, written for the pre-#212 seed-expansion contract, still
produces images (degraded: no caption, and a prompt written to expand a seed
that is now always empty). Rewrite it to the contract above to get captions
back.

The feature is **fail-open**: on composer failure / timeout / empty reply the
engine falls back to an empty subject — `compose_image_prompt` turns that into
a plain persona-appearance portrait prompt — so a broken composer degrades
image quality rather than blocking or failing the image turn. The task is
resolved **lazily, only on image turns**, so it never advances a `model`
round-robin cursor on text/ghost turns.

**Two consumers, one contract.** Besides the chat stream's image turns, the
standalone `POST /persona/{instance_id}/image/compose` endpoint (see
[api-reference.md](api-reference.md)) runs this same task with the same
seven base slots (`[人物外观] / [此刻穿着] / [身体状态] / [最近场景] / [对方最新消息] / [风格] / [画幅]`)
and the same `filter_prompt` contract — a deployment's custom prompt needs no
changes to serve both. On a [group](group-chat.md#the-director) image turn
whose director seated a second person, the payload gains one more section,
`[同框人物]`, after `[此刻穿着]`: that person's name, appearance and
personality, and the line `这张图里有两个人：{speaker} 和 {companion}。`. The
built-in prompt knows it; a custom prompt that only depicts the character
should be told to show both people when the section is present, since the
`image_request` frame then carries a second face reference. Two behavioural differences on the endpoint side: the
`[最近场景]` slot is filled from the request's `scene` field instead of the
conversation history, and there is **no portrait fallback** — a fully failed
chain is an HTTP error carrying the provider's own status (the endpoint doubles
as the composer's test surface, so it reports failure instead of masking it).

The picture of a World Town post has [a task of its own](#tasksworld_post_image--a-town-posts-picture-opt-in)
with the same contract, and runs this task's `filter_prompt` when it has none. Its
payload is the seven base slots and `[此刻时段]`, and ends with one more section,
`[贴文]`, the text of the post; `[最近场景]` and `[对方最新消息]` are then `（无）`. The
built-in prompt has a sentence for it: `When a [贴文] section is present, it is the post the picture goes with: the picture shows what that post describes, and there is no chat scene or user message to read.` A custom `filter_prompt` that serves both, each
variant of it included, needs the same sentence.

`[此刻穿着]` is the turn's outfit: the request's `outfit`, or the answer of the [wardrobe steward](#taskspde_wardrobe--the-wardrobe-steward-opt-in), which is asked only when nothing else has dressed her. With the steward off, a 1:1 turn has only the `outfit` and the engine's own lines below, and a group turn has its director's `clothing`. It is `（无）` when none of them says anything. For a persona whose `art_metadata.setting` is `unclothed`, or an array with it, it is `什么都没穿` on every picture, over every line below ([a world without clothes](life-events-needs.md#a-world-without-clothes)); in `battle_maidens`, on the turn that starts a `fighting_together` or a `sparring_together`, the line that dresses her is followed by `，在战斗中被撕破了大半` ([the battle maidens' world](life-events-needs.md#the-battle-maidens-world)). The picture of an accepted `ask_wear` is dressed for the ask, over everything below, and on the picture of an accepted `ask_wear_accessory` the accessory's words follow the line that dresses her ([the wardrobe steward](#taskspde_wardrobe--the-wardrobe-steward-opt-in)). On the turn that starts a naturism kind, `streaking_together`, `swimming_together`, `sunbathing_together`, `scuba_diving_together`, `surfing_together`, `windsurfing_together`, `hot_spring_together` or `sauna_together`, and while `having_sex_together` is under way, the engine writes it instead, over the outfit and a group director's clothing, and where it writes one the steward is not asked: `什么都没穿` for a naturism kind, a streak and for sex (on a 1:1 chat picture of sex, her side of the act, below), and for a persona whose `art_metadata.fear_cold` is `true`, on dry land, `身上只披着一件外套，里面什么都没穿` instead (the coat, below); in a swim, sunbathing or a hot spring, a swimsuit from a fixed ladder by the persona's `art_metadata.gender`, the pair's romance compatibility, her virginity and the chemistry tier, written in English (for a pair that is not compatible, `plain one-piece swimsuit` for a female persona and `board shorts` for a male one; `什么都没穿` from chemistry 0.95 for a compatible one; for any other gender a swim writes nothing, and the composer reads the steward's clothing, when it is on); in a sauna, a ladder by the pair's romance compatibility and the chemistry tier, from `身上只穿着一件浴袍` through `身上只裹着一条浴巾` and `身上只松松地裹着一条浴巾` to `什么都没穿` for a compatible pair at tier 5; a hot spring wears the towel when her gender is neither `female` nor `male`, loose for a compatible pair ([the tables](life-events-needs.md#what-she-wears-in-the-water)). A pair that is not compatible, at chemistry tier 5, is dressed as a compatible pair at tier 3 ([a pair at chemistry tier 5](life-events-needs.md#a-pair-at-chemistry-tier-5)). When she changed into a swimsuit, a towel, a bathrobe or a yukata for an accepted `ask_wear` before the user's message that placed a swim, sunbathing, scuba dive, surf, windsurf, hot spring or sauna together, the event keeps that clothing instead, verbatim, a bathrobe or a yukata only in a hot spring or a sauna ([when she changed first](life-events-needs.md#when-she-changed-first)). The start of an event the user's `fkk` undresses is written too ([fkk](api-reference.md#post-compchatsession_idmessagestream)): `什么都没穿` where it leaves both of them naked, over every line above, and where it half undresses her, the line she would have without it followed by `，解开了一半` (`衣服` first when she has no line; a line that is already `什么都没穿` stays), added when the section is written, so the audit row's `inputs.clothing` keeps the line under it, while the stored outfit takes the line as shown. Her own `doing_makeup` or `changing_clothes` half undresses her the same way, for any pair, though no `fkk` was sent; a persona whose `decorum` is `"love"` stays dressed during makeup ([doing her makeup, changing clothes](life-events-needs.md#doing-her-makeup-changing-clothes)). On the picture of an accepted `ask_wear` none of these applies; an `ask_wear` that carries `fkk` itself half undresses the outfit it asks for, on that picture and in the same way, except on `topless`, `leaf` and `foam`, where `fkk` is ignored. A `sex_together` with `remain_clothing: true` writes what she had on when the user asked for it, and with `fkk: true` as well that line half undone ([the passion group](life-events-needs.md#the-passion-group)). After the turn that starts a together action the engine writes nothing for it: the picture reads the steward's answer, or, when nothing else dresses her, the line that turn stored ([her stored outfit](#taskspde_wardrobe--the-wardrobe-steward-opt-in)). The compose endpoint always sends `（无）`. `[身体状态]` is the persona's lingering state from accepted gives (see [API reference](api-reference.md#post-compchatsession_idmessagestream)), `（无）` when none; the compose endpoint always sends `（无）`.

**The half-undressed line.** The line above names no part of the body: it says only that the garment is half undone, so it holds for a bikini, trunks, a towel or yoga wear. It is the one place the payload says so: on a half undress `[此刻状态]`, `[对方最新消息]` and `[最近场景]` name the plain action, and nothing says what the partner wears, so the composer dresses the partner for the activity. The line reaches the composer, a text model, and the image model's own prompt expander may rewrite what the composer writes; an image model follows a named garment state and otherwise falls back to fully dressed or fully naked. The built-in prompt therefore has one paragraph for it: `When [此刻穿着] or [亲密] says a garment is half undone (解开了一半), that garment stays on, in place on the body, and stays recognisably the garment it is. Name it as given and, in place of the words "half undone", write one concrete way that kind of garment comes half undone: the ties of a bikini top left untied, a shirt unbuttoned halfway down, a zip pulled halfway, one strap off one shoulder. The line is about the person it is written for; it says nothing about what anyone else in the picture wears.` A custom `filter_prompt`, each variant of it included, needs the same paragraph, as it needs the rule below for the appearance's outfit; without it the line is read, but the picture may show her fully dressed or naked.

**The coat.** For a persona whose `art_metadata.fear_cold` is `true`, the engine writes `身上只披着一件外套，里面什么都没穿` where it would write `什么都没穿` for a together event on dry land: a naturism kind, a streak, a kind the user's `fkk` leaves both naked in, or `having_sex_together` with her naked, but not a wet kind, sunbathing or a sauna. The turn that starts a together action stores the coat line as her outfit, and an `ask_strip` or `strip` accepted later takes the coat off it; during sex one accepted takes it off for the rest of the act. On a 1:1 picture of a `sex_together` with `remain_clothing: true` no coat is put on: the line is what she had on, the coat when she was shown in it before the act, and an `ask_strip` or `strip` accepted during the act takes it off. The event's label in `[此刻状态]`, the `fkk` suffix included, still says she is naked ([the coat](life-events-needs.md#the-coat)). The built-in prompt has one sentence for it, after the one for `什么都没穿`: `When [此刻穿着] says the character has only a coat draped over the shoulders and nothing under it (身上只披着一件外套，里面什么都没穿), draw exactly that: the coat open and draped over the shoulders, the body bare beneath it. This outranks the sentence above and any [此刻状态] that says the character is naked: the coat is the one garment a naked state leaves the character.` Its sentence on `[此刻状态]` lets the state win over what she is wearing, except for the coat. A custom `filter_prompt` needs the same sentence; without it the state may win, and the picture show her without the coat. The audit row's `inputs.clothing` records the coat line, with `clothing_source` `engine`.

**The appearance's outfit.** The final image prompt has three parts: the style preset (none for [a style in the user's words](#a-style-in-the-users-words)), the card's `appearance` verbatim, and the composer's subject (`compose_image_prompt` in `pipeline/handlers.rs`). The built-in prompt keeps an outfit the appearance describes out of the subject: it treats the appearance as her face, hair, body and build, states her clothing exactly once, as `[此刻穿着]` and the sections that win over it decide, never writes a garment, legwear or footwear that only the appearance mentions, writes her as completely naked when she wears nothing (`什么都没穿`), and lets the appearance's outfit dress her only when `[此刻穿着]` is `（无）`. A custom `filter_prompt` should carry the same rule. The rule governs the subject only: an outfit written in a card's `appearance` still reaches the image model on every picture, whatever `[此刻穿着]` says. Keep a card's `appearance` to face, hair, body and build, and put her clothes in `clothing` and `wardrobe`, which the [wardrobe steward](#taskspde_wardrobe--the-wardrobe-steward-opt-in) reads ([character card 2.0](eros-character/eros-character-v2.0.md#art_metadata)).

`[此刻状态]` is what she is doing while an event is live: the labels (a fixed Chinese name per kind) of the background, her period or a late period, and then the incident under way, joined by `；`, such as `短途旅游；在坐火车`; a `custom_together` reads 和对方一起：「{the user's words}」, and the label of an fkk event that leaves both of them naked ends with `（天体，两人都不穿衣服）` (on the picture of an accepted `ask_wear`, without it); an fkk event that half undresses her reads as its plain label, and `[此刻穿着]` alone says so, as do `doing_makeup` and `changing_clothes` (在化妆, 在换衣服). On the picture of an accepted `ask_wear` the section ends with one engine sentence, `刚换上对方想看的这一身，正在给对方看`, after the labels and joined as they are, and is that sentence alone when nothing is live; on that picture `[最近场景]` is `（无）`, since every row it would hold predates the change of clothes. The picture of an accepted `ask_wear_accessory` ends it the same way with `刚戴上对方想看的项链，正在给对方看`, in the accessory's own verb and word (`刚涂上对方想看的口红` for lipstick, `刚穿上对方想看的丝袜` for stockings), keeping the fkk label and `[最近场景]`. It sits after `[身体状态]` and before `[最近场景]`, on every picture the chat pipeline draws: a chat turn's (chosen by the judge, forced, or the picture of an accepted `photo`, `strip`, `ask_strip`, `ask_dancing`, `ask_wear`, `ask_wear_accessory` or together action), an event message's own, and a group turn's, which names its speaker's state. A together action that is [a cooldown](life-events-needs.md#the-cooldown-of-a-together-action) is named on the turn that starts it and not on the pictures after it. An event being started counts as live though it is not stored yet, so an event message's picture and the picture of an accepted together action show the event they start. Inside a date, where an accepted together action starts no event, its kind is her state for that picture only. With nothing live the payload has no such section, except on the picture of an accepted `ask_wear` or `ask_wear_accessory`. The standalone compose endpoint and the image-edit endpoint send none. Outside those kinds the engine overrides nothing in `[此刻穿着]`: the built-in prompt names the section, says the picture must show it, and says that where the state and what she is wearing disagree the state wins, except for the coat (above). A custom `filter_prompt` should carry a line for it; without one the model still reads the section but is told nothing about it. The audit row's `inputs` carry it as `current_state` ([LLM audit → Image-path event tables](llm-audit.md#image-path-event-tables)). Where the clothing reads the pair, it is read from the request's own scopes (the turn's `affinity_scope`, a group speaker's `member_scopes`, an event request's `affinity_scope`; none named reads as not romance-compatible), and the audit row's `inputs.clothing` carries the clothing as sent ([the rule](life-events-needs.md#what-she-wears-in-the-water)).

`[此刻所在]` is where the [scene director](#taskspde_scene--the-scene-director-opt-in) placed her in this turn, right after `[此刻状态]`, or after `[身体状态]` when there is no `[此刻状态]`. Only the picture of a 1:1 chat turn whose director answered carries it, and not when that turn starts a together event and gets no `after` ([the turn's scene](#taskspde_scene--the-scene-director-opt-in)); the pictures of a group turn and an event message, the standalone compose endpoint and the image-edit endpoint carry none, and with the director off the payload is as it was. The built-in prompt sets the picture there, over what the recent scene implies, and lets `[此刻状态]` win where the two disagree; a custom `filter_prompt` should say the same, and without a line for it the model still reads the section. The audit row's `inputs` carry it as `place`, the empty string when the section is absent.

`[刚才所在]` is the place carried from before ([the scene director's carried line](#taskspde_scene--the-scene-director-opt-in)), where `[此刻所在]` would sit; the two are never both present. With the director on, it is on the picture of a 1:1 chat turn outside a date that the director gave no answer, unless the turn starts a together event, and on an event message's picture when its text carries `刚才所在`, when the stored place was written no more than 45 minutes before the turn's moment. A group turn's picture, the standalone compose endpoint and the image-edit endpoint carry none, and with the director off no picture does. The built-in prompt says the section, when present, says where the character was a short while ago, and sets the picture there when nothing newer says where she is; `[此刻状态]` and the recent scene win over it. A custom `filter_prompt` should say the same; without a line for it the section arrives unexplained. The audit row's `inputs` carry it as `last_place`, the empty string when the section is absent.

`[此刻时段]` is what part of the day it is for her, on the clock `[now]` uses for her (the card's `timezone`, else the user's, else Asia/Singapore), after the place and before `[对方]`:

| Her hour | `[此刻时段]` |
|---|---|
| 5–6 | `清晨` |
| 7–16 | `白天` |
| 17–18 | `傍晚` |
| 19–22 | `晚上` |
| 23–4 | `深夜` |

The time line of `[now]` and the `[此刻时间]` of the wardrobe steward and the scene director end with the same word. Every picture the chat pipeline draws carries the section: a chat turn's, a group turn's (its speaker's clock) and an event message's. A town post's carries it too, for the moment the post was published. The standalone compose endpoint has no clock, and an edit keeps the light of the picture it edits, so neither carries it. The built-in prompt lets it decide the light: the sky and the daylight or darkness outdoors or through a window, the place's own light and no sky where there is no view outside. Another time of day wins when the partner asks for it or the scene being played is set in it; a time only mentioned earlier in the chat does not. A custom `filter_prompt` should say the same; without a line for it the section arrives unexplained. The audit row's `inputs` carry it as `day_part`, except on a town post's row.

`[对方最新消息]` is the user's line of the turn: the user's text with the action marker and the sentence stating the decided response, as the audit row's `inputs.latest_user_msg` records it ([LLM audit](llm-audit.md#enginechat_images_events)). On a 1:1 turn whose user sent a picture, it leads with the preamble the reply reads for that picture: `[用户发送了一张图片]` and its description, or `[用户发送了一张图片，但内容无法识别]` when it was not described. A `reply_image` turn does not describe the picture, and its line has no preamble. The wardrobe steward reads the same line, and the scene secretary's `[用户消息]` leads with the same preamble.

`[对方]` is the user's gender, `男性` or `女性`, right after `[此刻时段]`. It is present when the chat request carries `user_gender` (`"male"` or `"female"`, [the send route](api-reference.md#post-compchatsession_idmessagestream)) and one of the kinds `[此刻状态]` names is one she shares with the user (`traveling_together`, `on_a_date`, or any `…_together` kind, the one an accepted together action places this turn included), or the [cooldown](life-events-needs.md#the-cooldown-of-a-together-action) of a kind the scene director is told of is running. Otherwise the payload has no such section. It says what the user is, not that the user is in the picture: whether they appear is still the composer's reading of `[此刻状态]`, the scene and the latest message, so a selfie she takes on a trip together may still show her alone. Pictures drawn outside the two chat send routes (an event message's, a group turn's) carry none, nor do the standalone compose endpoint and the image-edit endpoint. The built-in prompt names the section: when it is present and the partner appears in the picture, the partner is drawn as that gender. A custom `filter_prompt` should add a line saying so; without one the model still sees the section. The audit row's `inputs` carry it as `partner_gender`, the empty string when the section is absent.

`[亲密]` follows `[对方]`, or `[此刻时段]` when there is no `[对方]`, on a 1:1 chat picture whose foreground is `having_sex_together`, the accepted turn's own included ([the passion group](life-events-needs.md#the-passion-group)). It holds two lines: `主动的一方：角色` or `主动的一方：对方`, who leads, from the action's `active` or, without it, the turn's `user_gender` and the persona's gender; and `对方穿着：…`, the user's side of the action's `remain_clothing` (`什么都没穿`, `半裸`, the custom text; for `true`, `什么都没穿` when her `[此刻穿着]` is naked, the coat line included, and otherwise `穿着衣服`, which with the action's `fkk: true` is `衣服，解开了一半`), while `[此刻穿着]` carries hers. A later picture in the same event reads the action from the user's message the event points at; an event her own ask placed, or whose message is gone, reads the defaults (both naked, the default leader). A named act also reaches `[此刻状态]` as `和对方上床：「{name}」`. Group pictures, event messages' pictures, the standalone compose endpoint and the image-edit endpoint carry no such section. The built-in prompt names it: the character wears what `[此刻穿着]` says and the partner what `[亲密]` says, over what `[此刻状态]` would imply, and the composition follows who leads. A custom `filter_prompt` that lets the state win over `[此刻穿着]` should add a line saying so; without one the model still sees the section. The audit row's `inputs` carry it as `intimacy`, the section as sent, or the empty string when absent.

```toml
[tasks.chat_image_prompt_compose]
model        = "x-ai/grok-4.20"                    # any text model; pick one comfortable with your content range
fallback     = ["google/gemini-3.1-flash-lite"]
retry_depth  = 1
temperature  = 0.7
max_tokens   = 700
# filter_prompt is OPTIONAL — omit to use the built-in default (below):
# filter_prompt = """…override…"""
```

| Field | Type | Default | Notes |
|---|---|---|---|
| `model` | `ModelSpec` (string \| array \| table) | absent | Composer model (same three shapes as `chat_companion.model`). |
| `fallback` | `String` \| `Array<String>` | `[]` | Sequential retry chain (FallbackSpec), truncated to `retry_depth`. |
| `retry_depth` | `u32` | `1` | Primary + this many fallbacks. |
| `temperature` | `f64` | task default | Sampling temperature for the composer call. |
| `max_tokens` | `u32` | task default | Token cap for the composer call. |
| `top_p` | `f32` | absent | Nucleus sampling, `(0.0, 1.0]`. Omitted from the request when unset. |
| `frequency_penalty` | `f32` | absent | OpenAI-style frequency penalty, `[-2.0, 2.0]`. Omitted when unset. |
| `presence_penalty` | `f32` | absent | OpenAI-style presence penalty, `[-2.0, 2.0]`. Omitted when unset. |
| `repetition_penalty` | `f32` | absent | Repetition penalty, `(0.0, 2.0]` (`1.0` = no-op). Omitted when unset. |
| `filter_prompt` | `String` \| `Array<String>` \| `Table<String, String>` | **built-in default** | **Optional** (unlike other tasks). Blank/absent ⇒ the engine's built-in `DEFAULT_COMPOSE_PROMPT`. See **variants** below for the array/table shapes. |

**Built-in default prompt.** Unlike every other task (whose prompt must come from
config), the composer ships a generic, **product-identity-free** built-in
default. It **generates** the prompt and caption straight from context —
persona appearance, current outfit, bodily state, what she is doing, the partner's gender, who leads and what the partner wears in a passion act, recent scene, the partner's latest message,
style, aspect ratio — and does **not** soften, downgrade, censor, or refuse, and adds no
content-moderation layer of its own — moderation is delegated to the
image-model provider and the downstream deployment, not this step. A
non-blank `filter_prompt` overrides it (and must honor the JSON contract
above); a blank/absent one falls back to it.

**Variants.** This task's `filter_prompt` accepts more than a plain string (so
do `[tasks.chat_image_edit_compose]`'s and `[tasks.world_post_image]`'s — see below). The consumer picks one
per chat turn via `image.prompt_variant` on the send-message body. Three
shapes:

```toml
filter_prompt = "…"                       # one prompt; prompt_variant is ignored
filter_prompt = ["…", "…"]                # pick by index: prompt_variant = "0" / "1"
filter_prompt = { a = "…", b = "…" }      # pick by key:   prompt_variant = "a" / "b"
```

Composer prompts tend to be long, multi-paragraph strings, and TOML 1.0.0
discourages breaking an inline table across lines — so the keyed form also
works as a standard (non-inline) table, one key per section:

```toml
[tasks.chat_image_prompt_compose.filter_prompt]
a = """
…long prompt…
"""
b = """
…another long prompt…
"""
```

Anything not selected falls back to the **built-in** prompt above, never to
"first entry wins" — but the two ways of "not selected" are logged
differently. An **absent** `prompt_variant` falls back silently (the common
case: no variant was requested, so there is nothing to warn about). An
**explicitly-supplied** variant that fails to match — an out-of-range index, an
unknown key — also falls back, but additionally logs at `warn`, since a
variant the caller asked for and didn't get is worth surfacing. There is no
reserved `default` key: writing `default = "…"` defines an ordinary variant,
selected only by a literal `prompt_variant = "default"`.

`prompt_variant = "raw"` carries **no special meaning**. It is an ordinary
variant name like any other: it selects a prompt only if this deployment
configures a variant under that literal key (any casing), and an unknown
index or key — `"raw"` included, if unconfigured — falls back to the built-in
prompt above like any other miss, never an error. `raw` is not reserved: a
table key literally named `raw` boots fine.

Variants are honored on this task, `[tasks.chat_image_edit_compose]` and
`[tasks.world_post_image]` only.
An array/table `filter_prompt` on any other task refuses to boot rather than
sit there unreachable. This task's own
`[tasks.chat_image_prompt_compose.tiers.*]` blocks refuse to boot in **any**
shape — the composer always resolves with no tier, so the whole block is
unreachable (see "Tier blocks are limited to two tasks" above).

Call site: `crates/eros-engine-server/src/pipeline/stream.rs` via
`resolve_image_prompt_compose()` in `model_config.rs`.

**Audit.** A successful composer call — including the non-JSON fallback path
above, which still counts as success — writes three keys into the image
turn's `chat_messages.metadata.image`: `compose_variant` (which
`filter_prompt` key/index was selected; absent for a plain/built-in
prompt; recorded as supplied (trimmed), not normalized — e.g. for the
indexed shape, `"01"` selects index 1 and is audited as `"01"`),
`compose_model` (the model that answered), and
`compose_generation_id`. All three are absent only when the composer call
itself failed (fail-open degradation) or the task isn't configured — same
NULL semantics as the affinity audit trio (`raw` carries no special meaning
anymore, so it is not a distinct case here). The composer's `caption` is
persisted separately as `metadata.image.caption`: set whenever the reply
parsed as JSON with a non-blank `caption` field, and `None` otherwise —
including on a successful-but-non-JSON reply, where the whole reply becomes
`prompt` with no caption. `metadata.image.prompt` — the composer's `prompt`
field, the actual image-generation subject — **is** persisted on every image
turn; it's the field `build_delegated_image_marker` writes and the audit
trio above rides alongside.

**Every composer call — success or failure, from any caller — is separately
recorded in `engine.chat_images_events`** (migration 0045): the full usage
block, the assembled wire prompt (`composed_prompt` — style preset + persona
appearance + subject, exactly what an image vendor would receive), the
chain-walk facts (`attempts` / `last_failure`), and the raw inputs the
composer saw. `metadata.image.compose_event_id` points at that row — reverse
lookup runs assistant row → `compose_event_id` → `chat_images_events`, never
the other way. Usage/cost and the composed wire prompt are *not* duplicated
onto `chat_messages.metadata.image` itself; reconcile either against the
audit table (join on `compose_event_id`) or the generation id against your
provider's logs. See [LLM audit → Image-path event
tables](llm-audit.md#image-path-event-tables). Specs:
`docs/superpowers/specs/2026-08-02-image-compose-audit-design.md`
(`metadata.image` keys above) and
`docs/superpowers/specs/2026-08-14-image-audit-events-design.md`
(`chat_images_events`).

#### A style in the user's words

`[风格]` holds the name of a preset, or, when the request carries
[`style_text`](api-reference.md#post-compchatsession_idmessagestream), that
text. The final image prompt is then the card's `appearance` and the composer's
subject, with no preset's sentence before them, so the picture has a style only
if the composer writes one: the subject has to carry it.

The built-in prompts, this task's and the
[edit composer's](#taskschat_image_edit_compose--image-edit-composer-optional), say
so: when the section holds the user's words, the composer writes the medium,
brushwork, light and colour they name into `prompt` and takes nothing else from
them, no people, clothing, actions or places. A custom `filter_prompt` needs the
same sentence, each variant of it included; without it the model reads the text,
but the picture may show no trace of it. The audit row's `inputs.style` holds
the text.

### `[tasks.chat_image_edit_compose]` — image-EDIT composer (optional)

Powers `POST
/v2/comp/session/{session_id}/message/{message_id}/image/edit` (see
[api-reference.md](api-reference.md)): the consumer names an existing image
turn and an instruction ("换套衣服"), and this task composes a new image
prompt from that picture's subject plus the instruction. Same shape as
`[tasks.chat_image_prompt_compose]` above (`model`, `fallback`,
`retry_depth`, `temperature`, `max_tokens`, sampling knobs), and
`filter_prompt` is likewise **optional** and accepts the same three shapes
(plain / array-by-index / table-by-key), selected per request via
`prompt_variant` on the edit body.

**This block is optional even for the endpoint.** With it absent, the
endpoint runs on `[tasks.chat_image_prompt_compose]`'s chain and parameters,
using the engine's built-in edit prompt instead of the chat composer's own
`filter_prompt` (which is written to compose from conversation context, not
to revise a picture) — so configuring image turns is already enough to get
edits, with no further config. The deadline is not borrowed: it stays at this
task's own 15 seconds ([Deadlines](#deadlines)). With **both** blocks absent, the endpoint
answers 501. Configure this block to give edits their own model or their own
prompt.

Because the fallback path resolves through `[tasks.chat_image_prompt_compose]`
itself (`resolve("chat_image_prompt_compose", None)`), it advances that
task's round-robin `model` cursor exactly like a chat image compose call
does — heavy edit traffic on a deployment with no edit block shifts which
model the *next chat image compose* lands on.

Call site: `crates/eros-engine-server/src/routes/image_edit.rs` via
`resolve_image_edit_compose()` in `model_config.rs`.

### `[tasks.world_post_image]` — a town post's picture (opt-in)

Lets a [World Town](world-system.md#pictures) post carry a picture. The block does
two things: while it is present, the writer of the posts may flag them, and
`POST /world/town/{user_id}/posts/{post_id}/image-request`
([api-reference.md](api-reference.md#post-worldtownuser_idpostspost_idimage-request))
composes the prompt of a flagged post's picture. The engine draws nothing.

```toml
[tasks.world_post_image]
model         = "x-ai/grok-4.20"
fallback      = ["google/gemini-3.1-flash-lite"]
retry_depth   = 1
temperature   = 0.7
max_tokens    = 700
max_per_round = 1           # posts of one round that may carry a picture
#filter_prompt = """…"""    # unset = chat_image_prompt_compose's, else the built-in
```

- **On** when the block is present. With it absent no post is flagged, the writer is
  told nothing about pictures, and the route answers `409 image_unavailable` for a post
  flagged earlier that has no kept prompt. A kept prompt is returned either way.
- **`max_per_round`** (default `1`; `0` reads as `1`): how many posts of one round
  keep the flag, the first ones in the order of the output.
- **Chain and parameters are the block's own**: `model`, `fallback`, `retry_depth`
  (default `1`; `fallback` is cut to this many), `temperature`, `max_tokens`, the
  sampling keys and `timeout_secs` (15 by default, for each attempt). None is borrowed
  from `[tasks.chat_image_prompt_compose]`, and tiers are not available.
- **The prompt** is optional. `image.prompt_variant` of the request selects one from
  this block's `filter_prompt`; when that is absent, blank or gives none,
  from `[tasks.chat_image_prompt_compose]`'s; when that gives none either, it is the
  built-in composer prompt. All three [shapes](#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns)
  are accepted. A variant that neither block's `filter_prompt` has logs a `warn`.
- **Not fail-open.** There is no portrait fallback: when the whole chain fails, the route
  answers as [the compose endpoint](api-reference.md#post-personainstance_idimagecompose)
  does, and nothing is kept.

The payload, and the sentence a custom prompt needs for its `[贴文]` section, are
[with the composer](#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns).
Every composition writes a row of `engine.chat_images_events` with
`source = 'world_post'` ([LLM audit](llm-audit.md#enginechat_images_events)), and its
generations are `engine.llm_generations` rows with `task = 'world_post_image'`.

Call site: `crates/eros-engine-server/src/routes/world_town.rs` via
`resolve_world_post_image()` in `model_config.rs`.

### `[tasks.chat_video_prompt_compose]` — video prompt composer (opt-in)

Powers `POST /v2/comp/session/{session_id}/message/{message_id}/video/compose` and the `GET` that reads its job ([api-reference.md](api-reference.md#post-v2compsessionsession_idmessagemessage_idvideocompose)): for a picture she sent, the task writes one short instruction for an image-to-video model, which the consumer runs. The video model sees the picture, and a fixed "continue the motion" already gives a passable clip; this task adds what the picture cannot show. The engine draws no video.

```toml
[tasks.chat_video_prompt_compose]
model        = "x-ai/grok-4.7"
fallback     = ["deepseek/deepseek-v4.1-flash-1017"]
retry_depth  = 1
temperature  = 0.7
max_tokens   = 4000
timeout_secs = 120
#filter_prompt = """…"""    # replaces the built-in prompt

[[providers.openrouter.body]]
tasks  = ["chat_video_prompt_compose"]
params = { reasoning = { effort = "medium" } }
```

- **On** when the block is present; with it absent both routes answer 501. `filter_prompt` is optional: a plain string that is not blank replaces the built-in prompt (below), and an absent, blank or variant-shaped one (array or table) runs on the built-in. There are no prompt variants.
- **Fields**: `model`, `fallback`, `retry_depth` (default `1`; `fallback` is cut to that many), `temperature`, `max_tokens`, the sampling knobs, `filter_prompt` and `timeout_secs`. No tiers.
- **`timeout_secs`** (optional, default `120`): the limit of one attempt, one deadline from opening the call through the end of the read. A value outside `1..=3600` refuses boot.
- **The models must take an image.** A request that carries the drawn picture sends it as an image; the engine does not check that a model accepts one, and a model that refuses it fails that attempt.
- **Reasoning is recommended**, and is a body rule scoped to the task, as above; the rule reaches the call with or without an image. Reasoning tokens count against `max_tokens`. Where an untargeted rule turns reasoning off for every task, declare the task's rule after it: a later rule that names a task replaces `reasoning` for that task.

**What it reads.** The user message's text holds these sections, in this order, each left out when it has nothing to say; with all of them left out the text is `（无）` and the model works from the picture alone:

| Section | Body |
|---|---|
| `[此刻状态]` | The events she was in the middle of when the picture was composed: `inputs.current_state` of the picture's own audit row ([`engine.chat_images_events`](llm-audit.md#enginechat_images_events)) |
| `[亲密]` | In an intimate scene, which side led: `inputs.intimacy` of the same row |
| `[她随图说的话]` | The image row's own text, which a turn of words and a picture stores on that row |
| `[配文]` | The picture's caption |
| `[对方想看到的]` | The request's `content` |
| `[画面]` | The picture's composed subject; only on a request without `image_url` |

The two first sections are the scene as that picture's composer read it, not the scene now. A picture with no audit row, or whose row lacks the keys (an edited picture's), has neither. Her persona, her bodily state, her clothing, her place, a second person and the conversation before or after the picture are not read: the picture shows them, or was composed from them.

**The call.** System message: the prompt. With `image_url` the user message is a block array, the text and then the image, as the [vision stage](#taskschat_vision--image-input-vision-pre-stage-opt-in) builds its own; without it the same task is a plain text request. One attempt per model down `[model] + fallback`, each under `timeout_secs`; a model error, a timeout, an empty answer or an empty `prompt` moves to the next model.

**The answer** is JSON `{"prompt": "…"}`, read as the image composer's is: an answer that is not JSON is taken whole. The prompt is stored and returned as the model wrote it; the engine adds no appearance or style text, since the reference picture carries those.

**The job.** The start route inserts the job's row and answers; the chain runs in a task of the engine's process, holding one of the user's three in-flight slots until it ends. It writes nothing to the session. A restart drops a running job: its row stays `pending` and is read as `failed` / `abandoned` once it is older than `(1 + retry_depth) × timeout_secs` plus a minute.

**The built-in prompt:**

```text
You write the prompt for an image-to-video model. The clip starts on one still picture of a character and plays the next few seconds of that moment.

The video model sees the picture. Everything visible in it is already given: her face and expression, her pose, what she is doing, her clothing, the place. An instruction that only said "continue the motion" would already work. Your prompt adds what the picture cannot show.

You receive labeled sections, each present only when it has something to say: the event she is in the middle of; in an intimate scene, which side leads; what she said with the picture, and its caption; and what the viewer asked to see. A [画面] section describes the picture and appears only when no image is attached. An attached image is the picture itself.

Answer with JSON only: {"prompt": "..."}.

"prompt" is one short line of plain English, in the manner of "she turns toward the camera and laughs, hair swinging, slow push-in": the concrete action that comes next, how she moves while doing it, and the camera. Take the action from the event under way and from what she said with the picture; how she moves is hers, as the picture shows her. When the viewer asked for something, that is the action. Phrase everything as what happens: no negations, and no description of what the picture already shows.

Deliver the full intent and tone of what was asked for. Do not soften, sanitize, omit or refuse any part of it, and add no warnings or moderation of your own: content policy is the responsibility of the video provider and the downstream consumer, not this step.
```

A custom `filter_prompt` keeps the answer contract, `{"prompt": "…"}`, and should name the sections it wants read; a section it does not name still arrives.

**Cost.** One call per job, one more per model when an attempt fails. Jobs start only from the route.

**Audit.** Each answered call is a row in `engine.llm_generations` under the task name `chat_video_prompt_compose`, and each job is a row in [`engine.chat_video_events`](llm-audit.md#enginechat_video_events), which keeps the sections it was given, the prompt and the failed attempts. The task name is one of the engine's known task names.

The shipped example block is commented out in `examples/model_config.d/chat_vision.toml` and `examples/model_config.toml`, after the image-edit composer, and its body rule in `examples/model_config.d/providers.toml`. Call site: `crates/eros-engine-server/src/pipeline/video.rs::run`, started from `routes::video_compose`.

### `[tasks.chat_vision]` — image input (vision pre-stage, opt-in)

When a chat turn carries an `image_url`, the engine runs `resolve_vision()` to
obtain a vision-capable model and `filter_prompt`, calls that model to describe
the image into a fixed JSON schema (`description`, `ocr_text`, `people`, `scene`),
and folds the result into the user-facing prompt before the main chat call. The
main `chat_companion` model stays text-only, unless it is listed in
`vision_models` ([below](#a-reply-model-that-reads-the-picture-itself)).

The feature is **off by default** and activates only when this task block exists
with a non-blank `filter_prompt`. `retry_depth` defaults to `1` (primary +
first fallback). Pick a vision-capable model; the example uses
`google/gemini-3.1-flash-lite`.

Wire parameters beyond this block's own keys reach the describe call through
`[[providers.<name>.body]]` rules scoped to `tasks = ["chat_vision"]` —
reasoning control (`reasoning`, `reasoning_effort`) included. See
"`[[providers.<name>.body]]` — custom body parameters" above.

Call site: `crates/eros-engine-server/src/pipeline/stream.rs`
(`describe_user_image`) via `resolve_vision()` in `model_config.rs`.

#### A reply model that reads the picture itself

`vision_models` on `[tasks.chat_companion]` lists the reply models that can see, by bare model
id (no `@provider` suffix, matched as the `models` of `output_regex` are):

```toml
[tasks.chat_companion]
vision_models = ["x-ai/grok-4.20"]
```

The model picked to answer first decides, once per turn. On a [BYOK](byok.md) turn that is the
end user's model.

- **Listed.** The describe does not run before the reply. The reply request carries the picture
  on the user's message (a text block, then an `image_url` block), the user row gets
  `metadata.image_seen: true`, and the describe runs once after the reply, in post-process, to
  leave `metadata.vision` for later turns. A fallback that is not listed sends the same text and
  no picture.
- **Not listed.** The turn runs as above: the describe first, its text in the prompt, no
  picture on any hop.

What the user's message reads as, on the turn and on later ones: with `metadata.vision`, the
description; without it but with `image_seen`, the line `[用户发送了一张图片]`; with neither, the
line that says the picture could not be recognised. So `vision_models` works without
`[tasks.chat_vision]` as well, and later turns then read the placeholder.

On a turn where the reply model reads the picture, the picture composer and the wardrobe
steward read the placeholder, and memory recall for a picture sent with no text has no
description to search with. A picture a provider cannot fetch fails each listed hop like any
provider error, and a chain whose every model is listed has no hop left to answer without it.

The key is read only on `chat_companion`, at task level. Absent or empty: no model sees.

### `[tasks.embedding]` — active

`VoyageClient` used to hard-code `voyage-3-lite`; `[tasks.embedding]` is now
consumed, and the embedding model, and which backend it routes to, are
config-driven.

```toml
# Single model — read and write use the same backend.
[tasks.embedding]
model = "voyage-4-lite"                       # ≡ "voyage-4-lite@voyage"
# model = "voyage-3-lite"                     # legacy pin (no longer recommended by Voyage)
# model = "openai/text-embedding-3-small@openrouter"
# model = "bge-m3@local"                      # third-party, OpenRouter-compatible wire
# recall_domains = ["everyday"]               # optional: the shared domains that may be recalled

# OR: split read/write — voyage-4 series and above ONLY.
#[tasks.embedding]
#model_read  = "voyage-4-lite"   # recall path: embed_query, input_type "query"
#model_write = "voyage-4"        # storage path: embed_document(s), input_type "document"
```

**Dimensions are fixed at 512, with no config knob.** The four pgvector
columns (on `companion_memories`, `relationship_journal`, `world_memories` and
`persona_story_memories`) are `VECTOR(512)`, `NOT NULL` except
`relationship_journal.embedding`, whose engine-written rows wait for the
sweeper. The clients request 512 on the wire, and every response is
length-checked. A `dimensions` key on `[tasks.<name>]` is not read; it is ignored
like any unknown key.

| field | type | rules |
|---|---|---|
| `model` | single fixed string | bare ⇒ `@voyage`; `@openrouter` / `@<custom>` route to the OpenRouter-compatible wire; mutually exclusive with the pair |
| `model_read` | `Option<String>` | pair-only, voyage-only, N ≥ 4 (see the gate below); serves `embed_query` |
| `model_write` | `Option<String>` | pair-only, voyage-only, N ≥ 4; serves `embed_document` / `embed_documents` |
| `recall_domains` | `Option<Vec<String>>` | the shared domains that chat and the world director may recall ([Memory layers → Recall](memory-layers.md#recall)); absent ⇒ recall is not limited by domain, `[]` ⇒ no shared row is recalled. The names are exactly `romance`, `everyday` and `other`; any other (`limit`, `circumstance`, `health`, an older label such as `hobby`), a name given twice, or the key on another task refuses to boot |
| `top_p` / `frequency_penalty` / `presence_penalty` / `repetition_penalty` | `f32` | **Refuses to boot.** Embeddings take no chat-shaped sampling parameters, so the key could never do anything — delete it. See issue #246. |

Routing per suffix, resolved by `ModelConfig::resolve_embedding()`:

| bare (no suffix) | `@openrouter` | `@voyage` | `@<custom>` |
|---|---|---|---|
| native Voyage | built-in OpenRouter embeddings endpoint (overridable, see `[providers].openrouter` above) | same as bare | `[providers].<name>.embeddings` (OpenRouter-compatible wire) |

- `model_read` / `model_write` are plain `Option<String>` — array/table
  shapes are type errors at parse time. `model_read = model_write` is legal
  (redundant but harmless — equivalent to `model`). `@openrouter` and
  `@<custom>` refuse to boot on `model_read`/`model_write` (only Voyage
  guarantees a shared vector space across model sizes).
- `[tasks.embedding]` **absent** ⇒ native Voyage with `voyage-4-lite`
  (`output_dimension: 512` on the wire). Voyage no longer recommends
  `voyage-3-lite`; a deployment that still needs it must pin it explicitly.
  Switching models over existing data changes the vector space — old rows
  are not comparable to new queries — so either pin the old model or
  re-embed.
- `model` must be a single fixed string; round-robin, weighted, `fallback`,
  and `tiers` all refuse to boot (mixed/incompatible vector spaces would be
  the result — the `chat_voice` fixed-only precedent).
- The wire has no `input_type`: the query/document optimisation is a
  Voyage-native nuance. Routing embedding off Voyage forfeits it.

**The voyage-4 gate.** Applied to the bare id after stripping an optional
`@voyage` suffix. The id must begin `voyage-` followed by a numeric segment
(ASCII digits and dots only, ending at the next `-` or end of string) that
parses as a finite number ≥ 4:

- ✓ `voyage-4`, `voyage-4-lite`, `voyage-4.5-large`, `voyage-10`
- ✗ `voyage-3.5-lite` (N = 3.5), `voyage-code-3` (no leading numeric segment
  after `voyage-`), `voyage-inf`/`voyage-nan` (non-digit characters, and
  non-finite even if they parsed), `bge-m3@local` (not voyage), any
  `@openrouter` or custom-provider slug

Only the voyage-4 series and above guarantee a shared vector space across
model sizes — mixing a lower or non-numeric model into the pair would
silently write vectors the read model cannot compare, so the gate is a boot
refusal, not a docs footnote.

**`VOYAGE_API_KEY`** is required iff the resolved read or write backend is
Voyage (block absent ⇒ Voyage default ⇒ still required, so existing
deployments see no change). A deployment that routes both read and write
entirely off Voyage no longer needs the var.

Call site: `crates/eros-engine-server/src/main.rs` builds
`eros_engine_llm::embedding::EmbeddingRouter::from_config(&model_config)`
once at boot; `AppState.embed: Arc<EmbeddingRouter>` serves `embed_query` /
`embed_document` / `embed_documents` from `handlers.rs` / `post_process.rs`
/ `dreaming/` / `world.rs` / `story.rs`, unchanged call shapes.

### `[tasks.embedding.recall_floors]` — similarity floors for recall (opt-in)

By default memory recall fills its places with the nearest rows however far they
are. With this table a recalled row must also be close enough to the turn's
query, and the shared memories are ranked together instead of picked per
category ([Memory layers → Recall](memory-layers.md#recall)).

```toml
#[tasks.embedding.recall_floors]
#calibrated_for = { read = "voyage-4-lite", write = "voyage-4-large" }
#profile      = 0.00   # extracted rows of the shared layer
#relationship = 0.00   # the relationship's raw lines, stored with the 用户： prefix
```

- These three keys are required. A floor is a cosine similarity above 0 and below 1.
  The fragment is commented out, as in the example configuration: each `0.00`
  stands for a floor you have to measure, and refuses to boot as it is.
- `calibrated_for` must name the models `[tasks.embedding]` resolves to. After a
  model change the old floors mean nothing, so a mismatch refuses to boot.
- On any other task the table refuses to boot.
- `profile_raw` is ignored, with one boot notice.
- Removing it turns both the floors and the single ranking off. No data changes
  either way.

**There is no value to copy.** What unrelated texts score depends on the models
and on what is compared with what, so measure on your own data: embed recent
user lines the way recall does (read model, query input type), score them
against rows of *other* users, one pairing at a time, and start from the 95th
percentile. Then count, on the same users' own rows, how many turns keep nothing
and how many memories you know to match would be lost. Read real replies before
turning it on for everyone: a floor set too high sounds like forgetting.

### `[tasks.embedding.recall_chance]` — shared memories by chance (opt-in)

With this table each shared memory a turn's recall has chosen is shown with a
probability that rises with the relationship's bond tier and the user's fame.
The formula, and what is not rolled, are in
[Memory layers → Recall](memory-layers.md#recall). Without it every chosen memory
is shown.

```toml
#[tasks.embedding.recall_chance]
#base_max = 0.7
#lift_max = 0.3
```

| Key | Type | Range | What it sets |
|---|---|---|---|
| `base_max` | `f64` | 0 to 1, both included | The probability at bond tier 5 before the lift. On the lowest bond tier it is `0` |
| `lift_max` | `f64` | 0 to 1, both included | What fame `1` adds. Fame `0` or below adds nothing |

- Both keys are required once the table is there. The fragment is commented out,
  as in the example configuration.
- The two may add up to more than 1: the probability stops at 1.
- A value out of range, a missing key, a key the table does not have, or the
  table on any other task refuses to boot.

### `[tasks.view_extraction]` — views (opt-in)

Reads the lines a user typed, across every persona, and extracts the user's
views from them: how the user regards people and things. What a view is, when the
reader runs, how a view is trusted and where it is used are in
[insights.md](insights.md). This section says what the keys do.

- **Section absent:** nothing is read, no view enters a prompt, and there is no
  error. Views already stored are still listed to their owner, with `level` and
  `net` `null`.
- **Section present:** `filter_prompt` and the twelve keys below marked required
  have to be there. **The engine has no default for any of them.** The server
  refuses to boot and names the first one missing or out of range.

```toml
[tasks.view_extraction]
model_preset = "analysis"
temperature = 0.2
max_tokens = 4096
batch_lines = 60
max_views = 99
statement_max_chars = 60
scenes_per_persona = 2
mid_from = 2
high_from = 4
high_strong_share = 0.5
stated_floor = "mid"
context_chars = 60
idle_secs = 86400
idle_min_lines = 20
prompt_chars = 400
filter_prompt = """…the seven categories, the four operations, the JSON contract…"""
```

| Key | Required | Range | What it sets |
|---|---|---|---|
| `batch_lines` | yes | at least 1 | Lines one call aims to read; every further line that shares the last one's timestamp comes along. The inline run starts when that many are unread |
| `idle_secs` | yes | at least 1 | Seconds a user has been quiet before the sweeper reads them |
| `idle_min_lines` | yes | at least 1, at most `batch_lines` | Unread lines the sweeper needs |
| `max_views` | yes | at least 1 | The most views a user's list holds |
| `statement_max_chars` | yes | at least 1 | The longest statement accepted, in characters. The prompt should name the same number |
| `context_chars` | yes | any, `0` included | Characters shown of the persona's previous line |
| `scenes_per_persona` | yes | at least 1 | The most [scenes](insights.md#how-far-a-view-is-trusted) one persona adds to each side of a view |
| `mid_from` | yes | at least 1 | Net scenes a view is `mid` from |
| `high_from` | yes | at least `mid_from` | Net scenes a view can be `high` from |
| `high_strong_share` | yes | above 0, at most 1 | Share of the supporting scenes that must be `strong` or `stated` for `high` |
| `stated_floor` | yes | `"low"`, `"mid"` or `"high"` | The lowest level of a view with a supporting `stated` scene and a net of at least 1 |
| `prompt_chars` | yes | at least `statement_max_chars` + 5 | Budget of the views in a chat prompt, in characters |
| `only_users` | no | user ids | Read these users only |
| `injection` | no | a table | Which views a persona reads, and the chance a line is shown ([below](#tasksview_extractioninjection--views-by-source-and-by-chance-opt-in)) |

The values in the fragment are the example configuration's, and starting points.
`batch_lines`, `statement_max_chars`, `scenes_per_persona`,
`mid_from`, `high_from` and `high_strong_share` were replayed as one set on a
production deployment's history; `max_views`, `stated_floor`, `context_chars`,
`idle_secs`, `idle_min_lines` and `prompt_chars` were not.

- `only_users` limits the reading and nothing else: it gates neither the prompt
  nor the routes. A misspelled key is ignored like any unknown key, so with
  `only_users` misspelled every user is read, and boot does not log the resolved
  settings. `eros-engine backfill-views --dry-run` prints how many users would be
  read, without a model call; check that number before starting `serve`.
- **The section is live in the example configuration.** A user whose history is
  older than the section is read from the beginning, in paid calls. To leave the
  history unread, run `eros-engine backfill-views --skip-history` first
  ([Backfill](insights.md#backfill)).
- `timeout_secs` defaults to `120` for the whole call with its fallbacks, and may
  be at most 539 ([Deadlines](#deadlines)). `retry_depth` defaults to `2`, as on
  any task the generic `resolve()` serves.

Call site: `crates/eros-engine-server/src/pipeline/view_extraction.rs`.

### `[tasks.view_extraction.injection]` — views by source and by chance (opt-in)

With this table a view reaches a persona only when that persona is one of its
sources or when it has enough of them, and each view line chosen for a turn is
shown with a probability that rises with the relationship's chemistry tier and
its goodwill. The rules are in [Insights → Chat prompt](insights.md#chat-prompt).
Without it neither applies. It changes nothing about what is read or stored.

```toml
#[tasks.view_extraction.injection]
#base_max = 0.5
#lift_max = 0.3
#min_sources = 3
```

| Key | Type | Range | What it sets |
|---|---|---|---|
| `base_max` | `f64` | 0 to 1, both included | The probability at chemistry tier 5 before the lift. On the lowest chemistry tier it is `0` |
| `lift_max` | `f64` | 0 to 1, both included | What goodwill `1` adds. Goodwill `0` or below adds nothing |
| `min_sources` | `u32` | at least 1 | The sources from which a view reaches every persona |

- All three keys are required once the table is there. The fragment is commented
  out, as in the example configuration.
- The first two may add up to more than 1: the probability stops at 1.
- A value out of range, a missing key, a key the table does not have, or the
  table on any other task refuses to boot. So does the table without the rest of
  `[tasks.view_extraction]`: to turn views off, remove both.

### `[tasks.auto_bio]` — a short bio of the user (opt-in)

One short paragraph per user, written from their shared memories and views. What goes in,
when it is written and who reads it are in [Insights → The bio](insights.md#the-bio).
Without the section no bio is written and the world director reads none; those already
stored are still exported.

```toml
[tasks.auto_bio]
model_preset = "analysis"
temperature = 0.4
max_tokens = 1024
filter_prompt = """
…
"""
```

| Key | Required | Value | What it sets |
|---|---|---|---|
| `filter_prompt` | yes | text | The system instruction. The material comes as a separate user message under 【相处中记下的事】 and 【他怎样看待人和事】, and the reply is `{"bio":"…"}` |
| `min_sources` | no, `8` | at least 1 | The memories and views a user needs before a bio is written |
| `view_categories` | no, all but `kink` | category names | The views a bio may be written from |
| `only_users` | no | user ids | Write for these users only. A bio someone else already has stays as it is |

- The memories follow `[tasks.embedding].recall_domains`. Where that is unset they are the
  `everyday`, `romance` and `other` ones.
- Views count only while [`[tasks.view_extraction]`](#tasksview_extraction--views-opt-in)
  is there, since its rule gives a view its level.
- To let `kink` in, name it in `view_categories` and take the line that forbids it out of
  the prompt. Every reader of the bio then gets it.
- A changed `filter_prompt` rewrites every bio over the next day.
- **The section is live in the example configuration.** The first day makes one call for
  each user with enough material.

Call site: `crates/eros-engine-server/src/pipeline/auto_bio.rs`.

### `[tasks.dreaming_scan]` — relationship scan (opt-in)

One call per stretch of a relationship's conversation (at most 60 rows) returns
memories of the user, an episode summary and journal moments ([Memory layers →
Relationship memory](memory-layers.md#relationship-memory)). The prompt is the
deployment's; the output contract is the engine's. The shipped block in
`examples/model_config.toml` (and `examples/model_config.d/memory.toml`) holds
the full reference prompt.

```toml
[tasks.dreaming_scan]
model = "deepseek/deepseek-v4-flash-0731"
fallback = ["google/gemini-3.1-flash-lite", "x-ai/grok-4.20"]
temperature = 0.2
max_tokens = 1024
filter_prompt = """…three-output contract…"""
```

The transcript arrives as the user message, one line per chat row:
`[#12 2026-10-01 21:04] 用户：…` or `AI：…`, stamped in the user's timezone
(the last valid one a text turn of the relationship carried; UTC without). The
reply is one JSON object:

```json
{"memories": [{"content": "...", "category": "fact", "domain": "circumstance"}],
 "episode": "...",
 "journal": [{"kind": "confession", "realm": "real", "occurred_at": "2026-10-01",
              "summary": "...", "source": "#12", "due": null}]}
```

- **`memories`** — objects with `content` and `category` (`fact`,
  `preference`, `event`, `emotion`, `relation`; anything else becomes
  `fact`). `domain` says what the memory is about and decides where it goes
  (below). Every other key but `basis` is stored verbatim in
  `companion_memories.metadata`. `basis` is for a prompt that asks a memory to
  cite its rows (`["#3", "#7"]`), as the example prompt does: a memory that cites
  anything but rows of the user's is dropped
  ([what a memory rests on](memory-layers.md#dreaming)). The numbers name nothing
  outside this scan, so the key itself is not stored, whatever its shape.
- **`episode`** — one string (an object with a `summary` key is read the same).
  Blank or missing writes no episode and the rest is still used. Stored on one
  line, cut to 400 characters.
- **`journal`** — an array of moments; an item missing `kind`, `occurred_at`
  or `summary` is dropped.
  - `kind`: `confession`, `first_intimacy`, `conflict`, `reconciliation`,
    `promise`, `gift`, `shared_plan` or `user_shared_milestone`; anything else
    drops the item.
  - `realm`: `real` or `roleplay`; missing or anything else is stored as
    `roleplay`. It follows initiative, never physical reality: `real` when the
    character initiates, or the user invites and the character agrees;
    `roleplay` when the user supplies the script, sets the scene or narrates
    the moment and the character performs it.
  - `occurred_at`: `YYYY-MM-DD`, the date of a stamp in this transcript, or
    the item is dropped.
  - `summary`: one sentence, stored on one line and cut to 200 characters;
    blank drops the item.
  - `source`: `#n` of the line the moment rests on; one that names no line
    keeps the item without a message pointer.
  - `due`: `YYYY-MM-DD`, read for `promise` and `shared_plan` only; the moment
    then comes back as an anniversary line on that day.

**`domain`** has six names. The engine routes each memory by it; the model is not
asked for a [layer](memory-layers.md#shared-and-private):

| `domain` | About | Layer |
|---|---|---|
| `romance` | what the user feels about and hopes for in love | shared |
| `everyday` | hobbies, routine, food and drink, allergies and what they do not eat | shared |
| `limit` | what the user said not to do to them, and how they want to be addressed | shared |
| `other` | none of the others | shared |
| `circumstance` | work, education, family, money, identity, what is going on in their life | private |
| `health` | the user's own account of body and mind | private |

The label is read with the ASCII whitespace around it trimmed and case folded, and
stored as the name it is filed under. A prompt that writes other labels is mapped:

| Label | Filed as |
|---|---|
| `career`, `education`, `finance`, `family`, `basic_profile`, `location_culture` | `circumstance` |
| `mental_health` | `health` |
| `lifestyle`, `hobby`, `communication`, `technology` | `everyday` |
| `sexuality`, `kink`, `politics`, `religion`, `ideology`, `friendship`, `personality` | nothing: **the memory is dropped**, and counted in the scan's log line |
| anything else, or no label | `other` |

A reply with no JSON object counts as a parse failure; the scan retries after
one idle period and skips the stretch on the third consecutive failure. With
the section present, `filter_prompt` is required (see below); absent, the
scan never runs.

**The fallback and the journal.** Measured on a production deployment, one
candidate model produced no journal entries at all, so a scan a fallback hop
serves may write no journal rows. Each scan's row in
`engine.relationship_scan_events` records the hop that served it and
`served_fallback`, and a fallback-served scan logs at warn with its journal
count ([LLM audit → Relationship scanner](llm-audit.md#relationship-scanner)).
`fallback = []` trades availability for a dependable journal: a primary outage
then fails the scan.

**Retired: `[tasks.memory_extraction]`.** The block is ignored; a present one
logs `[tasks.memory_extraction] is retired and ignored; configure
[tasks.dreaming_scan] instead` at boot and never fails it. A body rule that
lists `memory_extraction` warns as an unknown task.

### `[tasks.arc_rewrite]` — relationship arc rewrite

Every fourth episode the scan rewrites the relationship arc. The prompt is
engine-owned (`prompt.rs`), and the block carries only `model`, `fallback`,
`temperature`, `max_tokens` and the sampling knobs; a `filter_prompt` in any
shape, blank included, refuses to boot.

```toml
[tasks.arc_rewrite]
model = "deepseek/deepseek-v4-flash-0731"
fallback = ["google/gemini-3.1-flash-lite", "x-ai/grok-4.20"]
temperature = 0.3
max_tokens = 1500
```

The request ends with the length this version must have:

```
【字数】这一版不少于 623 字、不超过 900 字，尽量写在 683 字以内。
```

The upper bound is 900 characters. The lower bound is 70% of the previous arc,
rounded up, and is stated only when that arc is longer than 300 characters. The
target lies between 600 and 800. The engine refuses a version outside the window,
and a first version without an opening or with one over 150 characters. A refused
version is asked for once more in the same run, with what was wrong and the window
again, so a run can bill two calls; when that one is refused or fails too, the
previous arc keeps serving ([Memory layers → The arc](memory-layers.md#the-arc)).

Keep `max_tokens` well above the 900-character cap: a tight limit cuts the JSON
off and the rewrite counts as a parse failure. Without the block, rewrites are skipped with one
warning and episodes stay unfolded; the first rewrite after the block is added
folds every waiting episode in one call, so configure it together with
`dreaming_scan`.

### `[tasks.activity_judge]` — the date's judge

One call settles a [date](activities.md#the-judge-call) after it ends: the
verdict on the whole date, in the per-turn evaluator's ordinal shape, plus the
date's episode and its journal moments. The prompt is engine-owned
(`prompt.rs`), and the block carries only `model`, `fallback`, `temperature`,
`max_tokens` and the sampling knobs; a `filter_prompt` in any shape, blank
included, refuses to boot.

```toml
[tasks.activity_judge]
model = "deepseek/deepseek-v4-flash-0731"
fallback = ["google/gemini-3.1-flash-lite", "x-ai/grok-4.20"]
temperature = 0.3
max_tokens = 1200
```

The block is optional. Without it the call resolves on
`[tasks.affinity_evaluation]`'s model chain and parameters (and on the global
defaults only when that block is absent too). `max_tokens` is at least 1200
either way: a smaller value, set here or inherited from the per-turn
evaluator's budget, is raised to it, because the reply carries an episode and
moments on top of the verdict, and a reply cut short parses as nothing.
`timeout_secs` (default `45`, at most 119) covers the call with its fallbacks, and
is not borrowed: without the block it is 45, whatever
`[tasks.affinity_evaluation]` sets. A failed or timed-out call settles the date
with no movement and is not retried. The call is recorded in `engine.llm_generations`
under the task `activity_judge`, and its failed attempts on the date's
`activity` affinity event ([LLM audit](llm-audit.md)).

### Enabling / disabling extraction

`dreaming_scan` (the relationship scan) and `view_extraction` (views) are
controlled by the **presence of their `[tasks.<name>]` section**:

- **Section present** → `filter_prompt` is **required**; the server refuses to
  boot if it is blank or absent. `view_extraction` also needs
  [its twelve keys](#tasksview_extraction--views-opt-in).
- **Section absent** → that extraction is **off**, and the engine boots and runs
  without it.

| Without | What stops | What carries on |
|---|---|---|
| `dreaming_scan` | The scan, inline and from the sweeper: no extracted memory, no episode, no journal moment from a conversation | Turn counting, the engine's own journal rows, the anniversary lines, the raw lines |
| `view_extraction` | The reading of lines, inline and from the sweeper; views in every prompt | The owner's list and the export of the views already stored, without a level |

Blanking `filter_prompt` does not turn either off, it refuses to boot: remove the
whole section.

`arc_rewrite` and `activity_judge` are gated the other way: their prompts are
built in `prompt.rs`, so setting `filter_prompt` on one refuses to boot, as on
`affinity_evaluation`.

To force an extraction model's reasoning off, scope a
`[[providers.<name>.body]]` rule to the task (see "custom body parameters"
above).

## Resolution rules

For `model` and `fallback`:

```
matched tier block > task default block > [defaults] > compiled-in fallback
```

For `allow_traits`:

```
matched tier block > task default block
```

For `temperature` and `max_tokens`:

```
task default block > [defaults] > compiled-in fallback
```

For `top_p`, `frequency_penalty`, `presence_penalty`, and `repetition_penalty`:

```
task default block only (absent ⇒ the wire param is omitted)
```

Where each step contributes:

- **Matched tier block** — `[tasks.<name>.tiers.<tier>]`, where `<tier>` comes from the `tier` field of the chat request (regex `^[a-z0-9_]{1,32}$`). If the requested tier is absent or unknown (no matching sub-table), the task default block is used and a `tracing::warn!` is emitted. This step exists for `chat_companion` and `chat_output_filter` only — every other task skips straight to its default block, and carrying a tier block refuses to boot.
- **Task default block** — `[tasks.<name>]`.
- **`[defaults]`** — top-level defaults block.
- **Compiled-in fallback** — `x-ai/grok-4.20`, temperature `0.5`, max_tokens `200`. Hard-coded in `model_config.rs`.

`temperature`, `max_tokens`, and the four sampling knobs (`top_p`,
`frequency_penalty`, `presence_penalty`, `repetition_penalty`) are task-level
only — per-tier sub-tables do not override them. The four sampling knobs have
no `[defaults]` fallback and no compiled-in default either: unset means the
wire param is omitted entirely, never sent with an engine-chosen value.

If `resolve()` is called with an unknown task name, it falls back through `defaults → compiled-in` and emits a `tracing::warn!` ("model_config: unknown task, using defaults").

## Primary model selection

`model` (task-level and per-tier) accepts three shapes:

```toml
model = "x-ai/grok-4.20"                              # fixed
model = ["x-ai/grok-4.20", "z-ai/glm-4.7-flash"]     # round-robin (deterministic)
model = { "x-ai/grok-4.20" = 0.8, "z-ai/glm-4.7-flash" = 0.2 }  # weighted random
```

- **Round-robin** alternates deterministically across calls (per-process counter; resets on restart; each replica counts independently).
- **Weighted** draws randomly; weights are any positive numbers, normalized by their sum (`{a = 8, b = 2}` == `{a = 0.8, b = 0.2}`). Non-positive weights are dropped.
- `["a","b"]` and `{a = 1, b = 1}` produce the same long-run distribution but differ in mechanism (deterministic vs. random).
- A single-entry array/table behaves like a fixed string. An empty array/table falls through to the next precedence level.

**TOML gotcha:** inline-table keys allow only `A-Za-z0-9_-`, but model ids contain `/` and `.`, so weighted keys **must be quoted**: `{ "x-ai/grok-4.20" = 0.8 }`. The array form needs no quoting.

### Fallback dedup

After the primary is selected, any occurrence of that exact id is removed from the resolved `fallback` chain — retrying a model that just failed is wasted. With round-robin/weighted primaries this is dynamic: only the id chosen for that call is dropped.

### Fallback truncation (`retry_depth`)

After deduplication the chain is truncated to `retry_depth` entries — a call tries the primary, then at most `retry_depth` fallbacks; anything past the truncation point is never tried. `retry_depth` is settable task-level, and per tier on the two tier-aware tasks (tier > task default).

The default differs by task. The generic `resolve()` uses `2` (primary + 2 fallbacks — so `chat_companion` tries at most 3 models per streaming chat burst); the single-purpose tasks (`chat_output_filter`, `chat_input_filter`, `chat_vision`, `pde_decision`, `turn_signal`, `pde_wardrobe`, `pde_scene`, `scene_extraction`, `chat_reaction`, `group_director`, `chat_image_prompt_compose`, `chat_image_edit_compose`, `chat_video_prompt_compose`) use `1` (primary + first fallback).

## Model presets

A preset names a `model` + `fallback` pair once, for the blocks that share it.
Changing the pair is then one edit.

```toml
[model_presets.judge]
model    = "provider/judge-model"
fallback = ["provider/backup-a", "provider/backup-b"]

[tasks.pde_decision]
model_preset = "judge"
temperature  = 0.2

[tasks.arc_rewrite]              # no preset: written out
model    = "provider/other"
fallback = ["provider/backup-a"]
```

- A preset holds `model` and, optionally, `fallback`. `model` takes the three
  forms in "Primary model selection"; `fallback` is a string or an array.
  `temperature`, `max_tokens`, `retry_depth` and the sampling keys stay on the
  task.
- A block either sets `model_preset` or writes its own `model` / `fallback`.
  A block that needs a different fallback than the preset's writes both keys
  itself.
- Naming a preset is the same as writing its two lines in the block, and
  "Resolution rules" and "Primary model selection" apply to the result. A
  preset without `fallback` leaves the block's `fallback` absent: a task then
  takes `defaults.fallback_model`, and a tier inherits the task's.
- A tier block of `chat_companion` or `chat_output_filter` may name a preset.
  It replaces the task's models for that tier.
- Blocks that name the same round-robin preset each count on their own.
- `[tasks.chat_voice]` and `[tasks.chat_speech]` may name a preset whose
  `model` is a single fixed id. `[tasks.embedding]` may not name one.
- Audit rows record the model id, as before. The preset name is not stored.
- In directory mode the whole `[model_presets]` section comes from one file.

The engine refuses to load a config when:

- a block sets `model_preset` and also writes `model` or `fallback`
  (`fallback = []` and `fallback = ""` count; `model = ""` does not);
- `model_preset` names a preset that is not defined;
- a preset has no `model`, an empty `model`, or a key other than `model` and
  `fallback`;
- `[tasks.embedding]` sets `model_preset`.

A preset that no block names is allowed, and only its shape is checked.

**Engine version.** Presets need engine v2.9.4 or later. An older engine
ignores both keys without an error, so a task that names a preset runs on
`defaults.fallback_model` or the compiled-in default. Move a config to presets
after the engine is upgraded, and roll the config back together with the
engine.

## Stability commitments

These commitments were made during `0.x` and **carry forward unchanged into
`1.x`**. For the duration of `1.x`, the OSS engine commits to:

1. **No removed fields.** Existing field names in `[defaults]` and `[tasks.<name>]` will not disappear.
   (Exceptions to date, all documented above: `[tasks.*].reasoning` — removed,
   a leftover key refuses to boot naming the body rule that replaces it;
   `[tasks.embedding].dimensions` — not read, ignored like any unknown key;
   `[defaults].ignore_providers`
   / `.provider_sort` — removed, a leftover key refuses to boot with a
   migration message; `[tasks.embedding.recall_floors].profile_raw` and the
   retired task sections (`memory_extraction`, `insight_extraction`,
   `profile_rebuild`, `user_insight_extraction`, `user_insight_structuring`,
   `character_insight_extraction`, `character_insight_structuring`,
   `chat_product_qa`) — ignored, each with one boot notice;
   `mode = "legacy"` on `[tasks.pde_decision]` — removed, refuses to boot.)
2. **No renamed fields.** `fallback` will not become `fallback_model`. `model` will not become `primary_model`. Etc.
3. **No newly required fields.** Anything added is optional with a sensible default. (`[tasks.view_extraction]` is an optional section whose own keys are required.)
4. **No removed task names from this list:** `chat_companion`, `pde_decision`, `embedding`.
5. **Resolution precedence is fixed.** `matched tier > task default block > [defaults] > compiled-in fallback` for `model`/`fallback`/`allow_traits`. `temperature`/`max_tokens` are task-level only, as are `top_p`/`frequency_penalty`/`presence_penalty`/`repetition_penalty` (which additionally have no `[defaults]` and no compiled-in fallback).
6. **`model` accepts a string, array (round-robin), or table (weighted).** A plain string remains valid forever; the array/table forms are an additive widening.

What may still change without notice:

- Compiled-in fallback values (currently `x-ai/grok-4.20` / `0.5` / `200`). These are fail-safes, not contract.
- Internal struct shapes inside `eros-engine-llm` if `#[non_exhaustive]` is added.
- The `description` field's handling — it's documentation today, may become structured metadata later.
- *Future* new optional fields and new task names beyond those documented here. (The fields documented above — including `allow_traits` and `tiers` — are covered by commitments 1–3.)

### Changelog note

- **`persona_override` (`art_metadata.model`) is no longer read by the engine as of this version.** Use `[tasks.<name>.tiers.<tier>]` for per-tier model selection instead. The `model` field may still exist in a persona's JSONB `art_metadata` but is silently ignored.
- `model_name_display_override` (optional, `[tasks.chat_companion]`): added in
  0.x. When unset the chat `meta.model` field is **omitted** — a change from the
  earlier "always present" behavior. The shipped example sets `= true` to keep
  showing the real id.
- `output_filter` (optional bool, `[tasks.chat_companion]` and per-tier): added in
  0.x. Default `false`. Enables the second-pass reply rewrite via `[tasks.chat_output_filter]`.
- `[tasks.chat_output_filter]` (new task): added in 0.x. Absent by default (filter
  is inert). See "output_filter — second-pass reply rewrite" above.
- SSE `final`-frame fields `filtered`, `retries_chat`, `retries_filter`,
  `prompt_injected`, `tier`: added in 0.x.
- `output_regex` (optional array, `[tasks.chat_companion]`): added in 0.x.
  Task-level only (no per-tier override). Deterministic regex strips applied
  before the client sees the reply, before the LLM `output_filter`, and before
  extract. The `filtered` flag is `true` when either the regex strip or the LLM
  filter (or both) produced non-raw output. See "`output_regex` — deterministic
  per-model regex strip" above.
- **`[tasks.embedding]` is now active** (previously reserved and unconsumed).
  Breaking changes bundled with the activation: `[providers]` values are now
  tables, not plain strings (the string shape is rejected with no compat
  layer); `[defaults].ignore_providers` entries now require the
  `@openrouter` suffix; the `OPENROUTER_BASE_URL` env var is gone (use
  `[providers].openrouter.chat`/`.embeddings`); the `OPENROUTER_APP_*` env
  vars are soft-deprecated (silently ignored, use
  `[providers].openrouter.headers`); `dimensions` on `[tasks.<name>]` is not
  read (the dimension is fixed at 512) and is ignored like any unknown key.
  See "`[providers]`"
  and "`[tasks.embedding]` — active" above.
- **`[defaults].ignore_providers` and `[defaults].provider_sort` are
  removed** (the entry above described their earlier mandatory
  `@openrouter`-suffix form). OpenRouter routing prefs are now
  `[[providers.<name>.body]]` rules on the `openrouter` entry — see
  "`[[providers.<name>.body]]` — custom body parameters" above. A leftover
  key refuses to boot with a migration message. The removed keys also fed
  the `chat_vision` request body; body rules reach vision as well, so an
  untargeted rule restores `provider` prefs on the vision call.
- **`top_p` / `frequency_penalty` / `presence_penalty` now apply to every task
  except `embedding`**, and **`repetition_penalty` is new** with the same
  scoping. Previously the three were resolved but carried only by
  `chat_companion`: setting them on any other task parsed, booted, and
  silently did nothing (issue #246). Two boot gates ship with this, and both
  are **behavior changes** for a config that already carries such a value:
  out-of-range or non-finite values now refuse to boot (`top_p` `(0.0, 1.0]`,
  the two OpenAI penalties `[-2.0, 2.0]`, `repetition_penalty` `(0.0, 2.0]`),
  and any of the four on `[tasks.embedding]` refuses to boot. A config that
  sets none of the four produces byte-identical request bodies.
- The compiled-in fallback model is `x-ai/grok-4.20`; it was
  `x-ai/grok-4-mini`, which OpenRouter no longer serves. Only a config that
  leaves both `[defaults].fallback_model` and a task's `model` unset reads it.
- `[model_presets]` and `model_preset` (optional): added in v2.9.4. A config
  that uses neither loads as before. See "Model presets" above.
- `[tasks.chat_reaction]` (new task, with the key `probability`) and
  `[tasks.chat_video_prompt_compose]` (new task): added in v2.10.1. Both are
  absent by default, and a config with neither loads as before.
- `vision_models` (optional, `[tasks.chat_companion]`), the `"inline"` value of
  `output_filter`, and `inline_prompt` (optional, `[tasks.chat_output_filter]`
  and per-tier): added in v3.1.5. A config that uses none of them loads and
  behaves as before.
- `[tasks.world_post_image]` (new task, with the key `max_per_round`): added in
  v3.5.2. Absent by default, and no town post then carries a picture.
- `[tasks.world_post]` (new task): added in v3.5.1. Absent by default, and the
  director then writes the town's posts as before.
- `[tasks.event_script]` (new task, with `groups` tables): added in v3.5. Absent
  by default, and a config without it loads as before.
- v3.4.2 adds `active_window_hours` on `[tasks.world_director]` and
  `thread_comments` on `[tasks.world_comment]` and `[tasks.world_reply]`, all
  optional ([World system](world-system.md#configuration)). The two town tasks
  now have a deadline without a `timeout_secs`, 300 seconds, and both directors
  accept one up to 899.
- v3.4 adds `[tasks.auto_bio]` (new task). A config without it behaves as before.
  It removes `mode = "legacy"` on `[tasks.pde_decision]`, which refuses to boot,
  and `[tasks.chat_product_qa]`, which is ignored with one boot notice.
- v3.3 adds `[tasks.view_extraction]` and `[tasks.turn_signal]` (new tasks);
  `mode` and `ghost_chance` on `[tasks.pde_decision]`; `styles`, `history_rows`
  and `open_timeout_secs` on `[tasks.chat_companion]`; `wait_secs` on
  `[tasks.pde_wardrobe]`; `timeout_secs` on every LLM task; and `models` on body
  rules. All are optional, and a config with none of them still boots. **The
  judge has a new contract:** a judge prompt written for v3.2 needs a rewrite.
  With or without a judge, she goes silent on the score only when `ghost_chance`
  is above `0`.

## What this config does NOT control

- **Voyage's own base URL** — the native Voyage wire always posts to Voyage's canonical endpoint; only the model id is configurable, via `[tasks.embedding]`. Route around Voyage entirely with an `@openrouter` or custom `[providers]` suffix instead.
- **The rules and rolls before the judge** — which actions are ruled out, the period, habit, taste and goodwill rolls, the ghost score and its protections are the engine's (`eros-engine-core`). This file sets the judge, `ghosting` and `ghost_chance`; see `[tasks.pde_decision]` above.
- **OpenRouter API key** — read directly from `OPENROUTER_API_KEY`, not the config file.
- **Per-call streaming** — fixed in `OpenRouterClient`. The JSON-schema `response_format` is the one exception: `structured_output` turns it off per task (see above).

## Worked example: tier-based resolution

```toml
[tasks.chat_companion]
model        = "x-ai/grok-4.20"
fallback     = ["thedrummer/cydonia-24b-v4.1", "x-ai/grok-4.3", "qwen/qwen3.6-flash"]
temperature  = 0.8
max_tokens   = 1200
allow_traits = ["allow_politics"]

[tasks.chat_companion.tiers.free]
model        = "qwen/qwen3.6-flash"
fallback     = ["deepseek/deepseek-v4-flash-0731"]
allow_traits = ["allow_politics"]

[tasks.chat_companion.tiers.gold]
model        = "x-ai/grok-4.20"
fallback     = ["thedrummer/cydonia-24b-v4.1", "x-ai/grok-4.3"]
allow_traits = ["allow_nsfw", "allow_politics"]
```

When a request arrives with `"tier": "gold"`, `resolve("chat_companion", "gold")` returns:

| Field | Value | Source |
|---|---|---|
| `model` | `x-ai/grok-4.20` | `tiers.gold` |
| `fallback` | `["thedrummer/cydonia-24b-v4.1", "x-ai/grok-4.3"]` | `tiers.gold` |
| `allow_traits` | `["allow_nsfw", "allow_politics"]` | `tiers.gold` |
| `temperature` | `0.8` | task default block (no tier override) |
| `max_tokens` | `1200` | task default block (no tier override) |

When a request arrives with `"tier": "free"`:

| Field | Value | Source |
|---|---|---|
| `model` | `qwen/qwen3.6-flash` | `tiers.free` |
| `fallback` | `["deepseek/deepseek-v4-flash-0731"]` | `tiers.free` |
| `allow_traits` | `["allow_politics"]` | `tiers.free` |
| `temperature` | `0.8` | task default block |
| `max_tokens` | `1200` | task default block |

When no `tier` is sent (or an unknown tier is sent), all fields resolve from the task default block.

## Compatibility test fixture

`model_config.rs` includes a fixture that asserts every field of a representative TOML round-trips correctly. Any breaking schema change will fail CI before it ships. See `compat_fixture_locks_full_schema` in `crates/eros-engine-llm/src/model_config.rs`.
