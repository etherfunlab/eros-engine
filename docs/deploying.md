# Deploying

[English](deploying.md) · [中文](deploying.zh.md)

Two supported paths, in order of effort:

1. **Docker self-host** — pull the prebuilt GHCR image (or build from `docker/Dockerfile`); single-host VPS brings its own Postgres+pgvector.
2. **Embed as a library** — `core + llm + store` from crates.io into your own service, no HTTP layer.

## Prerequisites in all cases

- Postgres 16+ with the `pgvector` extension (≥ 0.7).
- An OpenRouter account (`OPENROUTER_API_KEY`).
- A Voyage AI account (`VOYAGE_API_KEY`) — required unless `[tasks.embedding]` routes both read and write off Voyage (see [Model config](model-config.md)); the default (no `[tasks.embedding]` block) still needs it.
- Either a Supabase project (for default JWT auth) or your own JWT issuer (implement `AuthValidator`).

## Subcommands

The binary has six modes (dispatched by `argv[1]`):

| Subcommand | Purpose |
|------------|---------|
| `serve` (default) | Run the HTTP server on `BIND_ADDR` |
| `migrate` | Apply pending sqlx migrations and exit |
| `seed-personas [dir]` | Read every `*.toml` in `[dir]` (default `/etc/eros-engine/personas` — the examples baked into the Docker image) and upsert as a persona genome |
| `print-openapi` | Dump the OpenAPI spec to stdout and exit (no DB, no env; used by the CI drift check) |
| `backfill-dreaming [--dry-run] [--min-rows N] [--limit N] [--instance UUID]` | Run the relationship scan over the history that predates live scanning (paid model calls), then exit |
| `backfill-views [--user UUID]... [--dry-run] [--skip-history]` | Run the views reader over the lines it has not read (paid model calls, except with `--dry-run` or `--skip-history`), then exit |

`seed-personas` is idempotent — re-runs update existing rows in place (matched by `name`), preserving UUIDs and FK references in `persona_instances`.

`backfill-dreaming` reads each relationship's history before the cursor its live scanning started from ([Memory layers → Relationship memory](memory-layers.md#relationship-memory)), oldest first, in segments of at most 60 rows, each through the normal scan with `kind = 'backfill'` on its event row. It runs against the same environment, database and model config as `serve`, beside a running server, and nothing runs it for you: it is never scheduled, `serve` never starts it, and it does not read `DREAMING_DISABLED`.

- **Plan first.** `--dry-run` prints one line per relationship (`instance_id`, `rows`, `segments`) and a total — `N relationships, R rows: C scan calls, about A arc rewrites` — and exits. It reads the database and the model config, needs no API key and makes no call. Every segment is one scan call; arc rewrites come to about the segments divided by four, per relationship, counting episodes already waiting for one; a segment that writes memories or journal rows adds one embedding call.
- **Flags.** `--min-rows N` skips relationships with fewer rows left (default 20, or 1 when `--instance` is given); `--limit N` takes at most `N` relationships, most rows first; `--instance UUID` takes that relationship only. Without `[tasks.dreaming_scan]` the command exits 2 before building any client; an unknown flag exits 2 with the usage line.
- **What it writes.** Episodes, journal rows and arc rewrites. Extracted memories only from segments holding a row newer than its session's `classified_at` (or from a never-stamped session), since the retired per-session sweeper extracted the rest. It never moves the live cursor; its progress is `backfilled_through_at`, so an interrupted run resumes where it stopped, and a failed segment stops that relationship until the next run.
- **Beside live traffic.** Each segment holds the relationship's scan claim, so a live scan waits at most one segment; a relationship a live scan holds is skipped and reported as `relationships skipped`. A real run ends with `segments: X ok, Y empty, Z failed; relationships skipped: S`.

The [v2.6.0 migration guide](migrating/v2-6-0-memory.md#backfill-dreaming) covers when to run it.

`backfill-views` reads the lines the views reader has not read, which on a deployment that adds `[tasks.view_extraction]` is each user's whole history ([Insights → Backfill](insights.md#backfill)). It runs against the same environment, database and model config as `serve`, beside a running server, and nothing runs it for you: it is never scheduled, `serve` never starts it, and it does not read `VIEW_EXTRACTION_DISABLED`. It needs the current schema, so run `migrate` first.

- **Plan first.** `--dry-run` prints totals only — `users: N; unread lines: N; calls: N (at most N for one user)` — and exits. It needs no API key and makes no call. The number of users is also the check on `only_users`: a misspelled key is ignored, so that everybody is read, and boot does not log the resolved settings.
- **Flags.** `--user UUID` (repeatable) limits the run to the users named; one outside `only_users` is named on stderr and left out. `--skip-history` moves each user's cursor to the present and reads nothing, so of the typed lines only later ones are read; with `--dry-run` it prints how many cursors would move. Neither of the two needs an API key. Without `[tasks.view_extraction]` the command exits 2; an unknown flag exits 2 with the usage line.
- **What it writes.** Views and their evidence, batch by batch, one model call each, at most the calls planned at the start and until less than a full batch is left.
- **Beside live traffic.** It takes the same claim as the live reader: a user being read at that moment is left to the next run, and a failed batch stops that user until then. A real run ends with `calls: X ok, Y empty, Z failed; users skipped: S`.

## Path 1: Docker self-host

Multi-arch (`linux/amd64` + `linux/arm64`) images of `eros-engine-server` are published to GitHub Container Registry for every `v*` tag (`docker/Dockerfile` builds the same artifact if you'd rather build your own):

```bash
docker pull ghcr.io/etherfunlab/eros-engine:latest   # or pin a version tag
```

For a single-VPS deployment that runs Postgres+pgvector next to the engine, a compose file along these lines works (the repo ships no compose file — write your own; adjust ports, volumes, env):

```yaml
# compose.yml (sketch)
services:
  postgres:
    image: pgvector/pgvector:pg16
    environment:
      POSTGRES_PASSWORD: postgres
      POSTGRES_DB: eros_engine
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U postgres"]
      interval: 2s
    volumes:
      - eros_pg:/var/lib/postgresql/data

  engine:
    image: ghcr.io/etherfunlab/eros-engine:latest  # pin a version tag in production
    depends_on:
      postgres:
        condition: service_healthy
    environment:
      DATABASE_URL: postgres://postgres:postgres@postgres:5432/eros_engine
      OPENROUTER_API_KEY: ${OPENROUTER_API_KEY}
      VOYAGE_API_KEY: ${VOYAGE_API_KEY}
      SUPABASE_URL: ${SUPABASE_URL}   # JWKS auth — the post-2025 Supabase default
      # SUPABASE_JWT_SECRET: ${SUPABASE_JWT_SECRET}   # legacy HS256 alternative
    ports: ["8080:8080"]

volumes:
  eros_pg:
```

Nothing migrates automatically — run the `migrate` subcommand before the first `serve` and again after every image upgrade:

```bash
docker compose up -d postgres
docker compose run --rm engine migrate
docker compose run --rm engine seed-personas /etc/eros-engine/personas  # optional: example personas (manual step — upserts by name)
docker compose up -d engine
```

**Upgrading an existing deployment across v1.6.x–v1.7.2?** That range is a four-release chain whose migrations are each safe only against the code one hop earlier — skipping a hop breaks live traffic for the length of the rollout (lost writes on some paths, failed reads on others). Read [migrating/v1-7-2-llm-generations.md](migrating/v1-7-2-llm-generations.md) before jumping versions. (Fresh installs are exempt.)

**Upgrading from before v3.4.2?** The baseline holds the v3.4.2 schema, and `migrate` refuses a database whose migration history stops before `0112`, the last migration of v3.4.2. Upgrade to v3.4.2 and run its migrations first, then upgrade to the current release. A database older than v3.3 goes through v3.3.2 on the way, in the order of [its own guide](migrating/v3-3-insight-3-0.md#the-upgrade-in-order), because its migrations drop tables; one older than v3.2.1 goes through v3.2.2 before that, one older than v3.1.4 through v3.1.5 before that, and one older than v2.3.1 through v2.3.1 before that. See [migrating/v3-5-migration-baseline.md](migrating/v3-5-migration-baseline.md).

At least one auth source must be wired — `SUPABASE_URL` (or `SUPABASE_JWKS_URL`) for asymmetric JWKS validation, or a non-empty legacy `SUPABASE_JWT_SECRET`. With neither, the engine refuses to boot — by design, so a misconfigured deploy fails loudly instead of silently rejecting every request.

**Model config:** the image bakes the sanitized `examples/model_config.toml` at `/etc/eros-engine/model_config.toml` and presets `MODEL_CONFIG_PATH` to it, so the container boots as-is. Note the baked example includes live `[tasks.world_*]` sections — harmless with zero world enrollments (no LLM calls), but the world sweepers do run; set `WORLD_DISABLED=true` if you want the [World system](world-system.md) fully inert. It also enables `[tasks.group_director]`; remove that block and every member of a group answers in join order (see [Group chat → The director](group-chat.md#the-director)). It has a live `[tasks.view_extraction]` too: a container running on it starts reading every user's chat history from the beginning, in paid model calls, after turns and from the idle sweeper. To avoid that first read, run `backfill-views --skip-history` after `migrate` and before `serve` (it skips the lines typed before that moment; button presses are counted in [a window of their own](insights.md#button-habits)), keep the reading to chosen users with `only_users`, or remove the section ([Insights → Backfill](insights.md#backfill)).

Conversely, `[tasks.chat_image_prompt_compose]` is commented out in the baked example — and the image-prompt composer is required for image capability, so out of the box image turns stay unavailable and image actions silently degrade to text until you configure that block. See [Model config → image-prompt composer](model-config.md#taskschat_image_prompt_compose--image-prompt-composer-required-for-image-turns).

For a real deployment, mount your own config and point `MODEL_CONFIG_PATH` at it — or set `MODEL_CONFIG_DIR` to a mounted directory of `.toml` fragments merged at boot. The two are mutually exclusive, and the image presets `MODEL_CONFIG_PATH`, so going the directory route means clearing it explicitly (`MODEL_CONFIG_PATH=` — empty counts as unset). See [Model config](model-config.md).

Place a real Caddy / Traefik / Cloudflare in front for HTTPS termination.

## Path 2: Embed as a library

If you don't need the HTTP layer — say you're building a different product on top of the affinity + memory pipeline — skip `eros-engine-server` entirely. The three library crates are published on crates.io:

```toml
[dependencies]
eros-engine-core  = "3.5"
eros-engine-llm   = "3.5"
eros-engine-store = "3.5"
```

(To track unreleased work, use `{ git = "https://github.com/etherfunlab/eros-engine", branch = "main" }` instead.)

Then construct a pool, repos, LLM clients, and write your own dispatch layer:

```rust
let pool = eros_engine_store::pool::build(&database_url).await?;
let openrouter = eros_engine_llm::openrouter::OpenRouterClient::new(or_key);
let voyage = eros_engine_llm::voyage::VoyageClient::new(voyage_key);

let affinity_repo = eros_engine_store::affinity::AffinityRepo { pool: &pool };
let mut affinity = affinity_repo
    .load_or_create(session_id, user_id, instance_id)
    .await?;

let signals = eros_engine_core::ghost::GhostSignals { … };
match eros_engine_core::ghost::decide(&affinity, signals) {
    GhostDecision::Reply  => { /* run chat */ }
    GhostDecision::Ghost => { /* stay silent */ }
}
```

The migration files ship with the `eros-engine-store` crate under `migrations/` — a baseline plus the increments since it. Apply them by calling the crate's entry, which the engine's own `migrate` subcommand uses too: `eros_engine_store::migrate(&pool)`. It folds a pre-baseline history onto the baseline before sqlx validates it, so pointing raw `sqlx::migrate!` / `sqlx migrate run` at the directory fails on an existing database (works only on a fresh one) and is unsupported.

## Bring-your-own auth

The default JWT validator is Supabase — JWKS asymmetric (ES256/RS256/EdDSA) via `SUPABASE_URL` / `SUPABASE_JWKS_URL`, with a legacy HS256 shared-secret fallback (`SUPABASE_JWT_SECRET`). Plug another IdP by implementing the trait:

```rust
use async_trait::async_trait;
use crate::auth::{AuthError, AuthValidator};
use uuid::Uuid;

pub struct MyValidator { /* … */ }

#[async_trait]
impl AuthValidator for MyValidator {
    async fn validate(&self, bearer: &str) -> Result<Uuid, AuthError> {
        // verify your token here, return the user_id
    }
}
```

Then inject your impl into `AppState.auth: Arc<dyn AuthValidator>`. The middleware (`auth::middleware::require_auth`) is generic over whatever validator you provide.

(`eros-engine-server` is intentionally not published as a library, so this is guidance for running a fork of the server. Path 2 embedders skip the HTTP auth layer entirely and enforce their own.)

## Bring-your-own Postgres

Anything compatible with the sqlx Postgres driver works — Supabase, Neon, RDS, Crunchy Bridge, plain self-hosted. Hard requirement: pgvector extension installed (`CREATE EXTENSION vector;`). The engine creates its own schema (`CREATE SCHEMA engine;` in `0000_baseline.sql`), so `engine` must not exist before the first `migrate`; apart from that it coexists cleanly with whatever else is in the database.

If you're sharing a database with another service, the engine's tables stay in `engine.*`. The one thing it writes in `public` is sqlx's `_sqlx_migrations` history table, so a co-tenant that also migrates with sqlx needs its own database.

### Supabase deployments — schema-exposure footgun

If your Postgres provider is Supabase **and** you've added `engine` to the project's Exposed Schemas list (Studio → Settings → API → Exposed schemas) so a co-deployed web app can read `engine.*` through `@supabase/supabase-js`, you've also potentially exposed every `engine.*` table to the publishable `anon` key — depending on which roles Studio's Permissions panel granted SELECT/INSERT/etc to.

The hazard: a holder of the publishable anon key (which ships in every browser bundle by design) can issue:

```bash
curl "https://<project>.supabase.co/rest/v1/chat_messages?select=*&limit=5" \
  -H "apikey: <publishable-anon-key>"
```

…and read every user's chat history if `anon` was ever granted SELECT on `engine.chat_messages`.

The migrations close this — `0000_baseline.sql` for the tables it creates, and each later migration for the tables it adds — by:

1. `REVOKE ALL` on every `engine.*` table from `anon` and `authenticated`
2. `REVOKE USAGE ON SCHEMA engine` from `anon` and `authenticated`
3. `ENABLE ROW LEVEL SECURITY` on every `engine.*` table (no policies — defense in depth; the `postgres` owner and `service_role` bypass RLS, which covers the engine binary and any server-side Supabase client)

The REVOKEs are guarded by `IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'anon')`, so non-Supabase Postgres deployments (Neon, RDS, plain self-hosted) skip them silently and only inherit the harmless RLS enable.

To audit your project independently of the migrations, run as the `postgres` role:

```sql
-- Which tables in engine.* are missing RLS?
SELECT relname FROM pg_class
 WHERE relnamespace = 'engine'::regnamespace
   AND relkind = 'r' AND NOT relrowsecurity;

-- Which engine.* tables expose anything to anon / authenticated?
SELECT grantee, table_name, privilege_type
  FROM information_schema.role_table_grants
 WHERE table_schema = 'engine'
   AND grantee IN ('anon', 'authenticated');
```

Both queries should return zero rows after the migration applies.

## Operational notes

### Prompt logging (debug, optional)

Set `PROMPT_LOG_DIR` to capture the fully-assembled main-reply prompt for each
turn as one human-readable file (header + per-message blocks). It is **off by
default**, **operator-only** (files contain raw chat content), and writes
fire-and-forget so it never blocks or fails a reply. On a group turn each
speaker's prompt is its own file, with a `# speaker:` header line and the
speaker's member session id at the end of the file name. Point it at a mounted
volume you control:

```yaml
# docker-compose: mount a volume and set the env
services:
  engine:
    environment:
      PROMPT_LOG_DIR: /data/prompt-logs
    volumes:
      - ./prompt-logs:/data/prompt-logs
```

```toml
# fly.io: declare a mount + the env (illustrative)
[mounts]
source = "prompt_logs"
destination = "/data/prompt-logs"

[env]
PROMPT_LOG_DIR = "/data/prompt-logs"
```

There is no built-in rotation or retention — manage the volume yourself.

### World system (experimental, optional)

The [World system](world-system.md) (World Memories simulation + World Town
feed + World Stories per-instance life simulation) is fully off by default:
without a `[tasks.world_director]` model-config section it spawns no sweepers
and runs zero per-turn queries. Turning it on is a config + data decision, not
a deploy change:

1. Add the `[tasks.world_*]` sections to your model config (see
   [`examples/model_config.toml`](../examples/model_config.toml)).
2. Enroll owners by inserting rows into `engine.world_enrollments` over a
   `service_role` / owner connection (the engine only reads this table); set
   `town_enabled = true` per owner to also enable the feed, and
   `stories_enabled = true` to also enable World Stories.

- `engine.world_worldviews` — optional per-owner custom worldview text
  (1..=10000 chars). Downstream-written, engine-read. Enrolment is the only
  switch: an enrolled owner without a row (or with blank content) runs on the
  worlds its characters' cards name (`art_metadata.setting`), and the custom
  text, when there is one, is laid over them as the frame. Writing, changing,
  blanking or deleting the text resets that owner's world on the next tick
  (published town posts are kept as history); a card's `setting` or the
  roster changing resets nothing.

Operational switches, all optional:

| Variable | Effect |
|----------|--------|
| `WORLD_DISABLED=true` | Master off: no sweepers, no prompt injection, zero cost |
| `WORLD_PROMPT_DISABLED=true` | Simulate + accumulate, but don't touch chat prompts (staged-rollout valve) |
| `WORLD_TICK_SECS` | Tick of the director and story sweepers (default 300; `0` disables every world sweeper) |
| `WORLD_TOWN_DISABLED=true` | Town only: no post generation, no town sweeper; memories keep running |
| `WORLD_STORIES_DISABLED=true` | Stories only: no life rounds, no `[world_stories]` injection; memories keep running |
| `WORLD_STORIES_PROMPT_DISABLED=true` | Keep simulating lives, but don't touch chat prompts (staged-rollout valve) |

[Relations between personas](world-system.md#relations-between-personas) are
the one part that needs none of this: every chat turn makes one small read for
the texts a client wrote, and the prompt changes only when there is one. What
grew between the personas follows the switches above. See the [v3.2.1
migration guide](migrating/v3-2-1-persona-relations-and-world-rounds.md).

Cost shape: one director call per enrolled owner per `interval_hours`, with
or without a custom worldview, plus (town only) activity-gated hourly comment
rounds and per-owner-capped replies, plus (stories only) per-instance life
rounds on their own cadence. A world nobody interacts with costs exactly the
director call, or nothing past `active_window_hours` once you set that key on
`[tasks.world_director]` (unset by default), and an enrolled owner with no
active character costs none. To keep one owner idle for good, delete its
`engine.world_enrollments` row. Details, data model, and the boot-validation rules are in
[World system](world-system.md).

- **Env vars:** the complete variable list lives in [`.env.example`](../.env.example); it is deliberately terse — details live in this guide and in [model-config.md](model-config.md).
- **Affinity tuning:** the write pipeline's knobs — `AFFINITY_GRADE_UNIT_BOND`, `AFFINITY_GRADE_UNIT_CHEM`, `AFFINITY_NEG_FACTOR`, `AFFINITY_TIER_DECAY`, `AFFINITY_CROSS_PENALTY_RATIO`, `AFFINITY_CROSS_PENALTY_START`, `AFFINITY_DELTA_THRESHOLD`, `AFFINITY_DEMO_BOOST`, plus the endpoint-derivation trio `AFFINITY_FLOOR_RATIO` / `AFFINITY_TIME_DECAY_RATE` / `AFFINITY_TIME_DECAY_FLOOR` — are all optional and fall back to their defaults. See [Affinity model → Write pipeline](affinity-model.md#write-pipeline). Four more, also optional, set how many turns a line is judged over and what that verdict is worth: `AFFINITY_CHEM_WINDOW_TURNS` (default `3`), `AFFINITY_BOND_WINDOW_TURNS` (`5`), `AFFINITY_CHEM_WINDOW_WEIGHT` (`2`) and `AFFINITY_BOND_WINDOW_WEIGHT` (`1`). See [Affinity model → Windows](affinity-model.md#windows). A settled [date](activities.md) adds three more, also optional: `AFFINITY_ACTIVITY_TURN_SHARE` (default `0.25`, the weight of one substantive turn of a date), `AFFINITY_ACTIVITY_TURN_CAP_SHORT` (`12`) and `AFFINITY_ACTIVITY_TURN_CAP_MID` (`32`), the most turns that count on a `short` and a `mid` date. See [Affinity model → Dates](affinity-model.md#dates).
- **Echo cancellation:** each text turn injects a window of the session's recent messages (sized under *Noise cancellation* below), and models repeat themselves — measured across seven production models at 0.57%–15.38% of assistant turns, with no model at zero. A duplicate left in the window raises the probability of another copy, which is then stored and injected again. So within the messages one turn injects, any non-empty string occurring more than once is dropped in all of its occurrences, except the current turn's own user message, which is never dropped. Dropped slots are not backfilled. Comparison is byte-exact and role-blind. `CHAT_ECHO_CANCELLATION_DISABLED=1` opts out; the voice path has its own window and is unaffected. Turns that dropped something log one `INFO` line with counts only — no message content. Design: [echo cancellation](superpowers/specs/2026-08-19-chat-echo-cancellation-design.md).
- **Noise cancellation:** a text turn injects a window of the session's history ending at the turn's own user message (not simply the session's newest rows — on the async queue path newer traffic can exist above it). Its size is [`[tasks.chat_companion] history_rows`](model-config.md#history_rows--the-replys-history-chat-task-only): default 3 rows, `1..=60`, the turn's own user message included. The previous exchange (the user's last message before this one and everything after it) is kept whatever the number, and so are at least two rows before the current one, both as far as the rows fetched (`max(history_rows, 20)`) hold them, so more rows than the number can be sent. The strips below apply to every assistant row injected. The leading sentence goes — that opening sentence carries the style the model copies from itself (`唔` / `啊` / `嗯啊`) and almost none of the information. So do parenthesized action blocks (`（凑近）`-style stage directions), and the whitespace left behind is collapsed — blocks are self-propagating: what the model sees in its own recent replies it goes on to write more of, and an instruction alone cannot override what the history demonstrates, so the prompt stops showing them; the `[output]` line's annotation ban covers the spontaneous remainder. Stored `content` keeps the original text; only the injected copy is stripped. An assistant row left empty by the strips is dropped rather than sent as empty content, which some providers reject; user rows are never stripped. The per-turn `[reactions]` fragment (reactions set since the user's previous message) quotes each reacted message with the same strips — the original text when they leave nothing — unless noise cancellation is off, and wherever that message sits: a reaction on a message older than the window still reaches the model. `CHAT_NOISE_CANCELLATION_DISABLED=1` injects the twenty newest rows whole, whatever `history_rows` says; group seats keep a twenty-row window of their own, and replies in the `emotional`, `erotic` and `drowsy` tones carry no history. Turns where the strip emptied a row or the window left rows out log one `INFO` line with counts only — no message content. Design: [echo cancellation plus](superpowers/specs/2026-09-02-echo-cancellation-plus-design.md).
- **Background sweepers:** `serve` runs seven background loops: the dreaming (relationship scan) sweeper, the views-reader sweeper, the bio sweeper, the [world director, World Stories and World Town](world-system.md) sweepers, and the chat queue worker (below). Each has its own switch: `DREAMING_DISABLED=1`, `VIEW_EXTRACTION_DISABLED=1`, `AUTO_BIO_DISABLED=1`, `WORLD_DISABLED=true` (all three world sweepers; `WORLD_STORIES_DISABLED=true` and `WORLD_TOWN_DISABLED=true` stop the stories and the town one alone, see [World system](#world-system-experimental-optional)) and `CHAT_QUEUE_DISABLED=1` (below). The first also stops the scan a text turn runs inline; the second stops its sweeper alone, and the run after a turn goes on. Neither the scan nor the views reader is on the reply path. Each 1:1 turn counts toward its relationship's scan, and a text turn that finds 20 turns waiting scans the relationship inline. The dreaming sweeper wakes every `DREAMING_TICK_SECS` (default 300), embeds the journal rows the engine wrote without a vector, then scans up to 10 relationships with at least 3 pending turns whose last counted turn is older than `DREAMING_IDLE_SECS` (default 3600); a scan claim older than `DREAMING_CLAIM_STALE_SECS` (default 600) is treated as a crashed worker and re-claimed. `DREAMING_DISABLED=1` (or `DREAMING_TICK_SECS=0`) stops the inline scan as well as the sweeper, and neither runs without `[tasks.dreaming_scan]`; turns are still counted and the engine's own journal rows still written. `DREAMING_VOICE_DISABLED=1` leaves voice sessions out of the scan and stops voice turns from counting (by default calls are scanned with the text rows of the same relationship — see [memory-layers.md](memory-layers.md#voice-turns)). History from before a relationship's first counted turn is read only by the `backfill-dreaming` subcommand ([Subcommands](#subcommands)). The views-reader sweeper wakes every `VIEW_EXTRACTION_TICK_SECS` (default 300; `0` also stops it) and takes up to `VIEW_EXTRACTION_BATCH` users (default 20) whose newest session activity is past what has been read and older than `idle_secs`, and who hold at least `idle_min_lines` unread lines, longest idle first, one batch each. A 1:1 text turn or a group turn that finds `batch_lines` lines unread also reads one batch in its post-processing, and `VIEW_EXTRACTION_DISABLED` does not stop that run. Neither runs without `[tasks.view_extraction]`, which holds those three keys; removing the section is how all reading stops. See [Insights → When it runs](insights.md#when-it-runs). The bio sweeper wakes every `AUTO_BIO_TICK_SECS` (default 300; `0` also stops it) and looks at up to `AUTO_BIO_BATCH` users (default 20), each at most once a day; it needs `[tasks.auto_bio]` and migration `0111` ([Insights → The bio](insights.md#the-bio)). Instances sharing a database may all run it, or one alone.
- **Async chat queue (optional):** `POST /v2/comp/session/{session_id}/message/async` (see [API reference](api-reference.md#post-v2compsessionsession_idmessageasync)) hands a chat turn to a background worker instead of streaming it; the reply lands in `engine.chat_messages` for pickup via history or Supabase Realtime. `CHAT_QUEUE_DISABLED=1` stops the worker only, mirroring the other sweepers — enqueues still succeed, they just sit `pending` until re-enabled. (Stream turns still self-drive with the worker off, but the reaper is off too: a crashed stream turn's `claimed` row is never recovered and blocks that session's async turns until the worker is re-enabled.) The worker wakes every `CHAT_QUEUE_TICK_SECS` (default 5, plus an immediate nudge per enqueue) and runs up to `CHAT_QUEUE_CONCURRENCY` (default 4) turns at once; a claim older than `CHAT_QUEUE_GEN_TIMEOUT_SECS` + `CHAT_QUEUE_CLAIM_STALE_SECS` (defaults 300 + 300) is treated as a crashed worker and re-claimed — the stale window is grace *beyond* the generation deadline, so a still-running turn is never reaped mid-drive; a turn gets up to `CHAT_QUEUE_MAX_ATTEMPTS` (default 3) attempts in total before it's marked `failed`; on SIGTERM or SIGINT the worker stops claiming, aborts the turns it is driving and puts their claims back to `pending` (the attempt still counts, and a turn released on its last attempt is driven once more), so with several instances on one database another one picks them up at its next wake instead of after the stale window — the release is one statement, so a stop grace of a few seconds is enough, and a process that is killed, or a turn claimed by its own request (a stream turn, a group turn), still waits the stale window out; one generation is capped at `CHAT_QUEUE_GEN_TIMEOUT_SECS` (default 300); and `CHAT_QUEUE_PENDING_CAP` (default 20) is the per-session enqueue depth that returns `429 rate_limited`. Zero or negative values for any of these knobs fall back to the defaults — except `CHAT_QUEUE_CONCURRENCY=0`, which is meaningful: the worker claims nothing (reap-only), a second kill switch. One turn of a session runs at a time, the newest message first; plain text messages that piled up behind a running turn are [answered together](api-reference.md#post-v2compsessionsession_idmessageasync), and each still counts toward the cap until that turn is over. Stream turns ride the same table as born-claimed rows (single attempt, settled by the request's own drive task); the worker only ever touches them if the process died mid-turn and the reaper recovered the row. A group turn the reaper releases is settled as failed with one notice instead of being driven again as a 1:1 turn (see [Group chat](group-chat.md#failure-and-settle)). Design: [async chat endpoint](superpowers/specs/2026-08-20-async-chat-endpoint-design.md), [burst merge](superpowers/specs/2026-12-27-async-burst-merge-design.md).
- **Message reactions:** `CHAT_REACTION_EMOJI` narrows which emoji users may react with — a comma-separated list such as `👍,❤️,😂,🔥`. Unset or blank allows every standard emoji. Entries match on their base, so listing `👍` allows every skin tone of it. An entry that is not exactly one standard emoji refuses boot, naming the entry. Clients read the effective range from `GET /v2/comp/reactions`. With [`[tasks.chat_reaction]`](model-config.md#taskschat_reaction--she-reacts-to-the-users-message-opt-in) configured she reacts to the user's messages too, from the same range and at the rate the block's `probability` sets. Migration `0094` drops the constraint that kept reactions on her rows; run `migrate` before starting the image that carries it, or each of her reactions fails with a warning. See the [v2.10.1 migration guide](migrating/v2-10-1-chat-reaction.md). In a [group](group-chat.md#reactions) every seated member rolls for herself on the same block. Migration `0096` creates their table, `engine.chat_message_reactions`; run `migrate` before starting the image that carries it: without the table a group's history routes answer `500`, with the task on or off, and each member's reaction fails with a warning. See the [v2.10.3 migration guide](migrating/v2-10-3-groups-of-seven-and-group-reactions.md).
- **Video prompt composer (optional):** [`[tasks.chat_video_prompt_compose]`](model-config.md#taskschat_video_prompt_compose--video-prompt-composer-opt-in) turns on two routes that write an image-to-video prompt for a picture she sent ([API reference](api-reference.md#post-v2compsessionsession_idmessagemessage_idvideocompose)); without the block they answer `501`. The task needs a model that takes an image, and reasoning is recommended, as a body rule scoped to the task.
  - Migration `0095` creates its table, `engine.chat_video_events`. Run `migrate` before starting the image that carries it: without the table, with the task on or off, the erase route fails after committing its tombstone (a repeat call once the table exists completes the erasure), and with the task on the start route answers `500`. See the [v2.10.1 migration guide](migrating/v2-10-1-video-prompt-compose.md).
  - A job runs in the engine's process: a restart or a deploy drops the jobs in flight, and the read route reports them as `abandoned`.
- **Reasoning and deadlines:** reasoning is set by [`[[providers.<name>.body]]` rules](model-config.md#providersnamebody--custom-body-parameters), which can be kept to a task, a tone or a model; the example config leaves it off for every task but `group_director`. A model that reasons takes longer and spends `max_tokens` on it, so give it room in `timeout_secs` as well ([Model config → Deadlines](model-config.md#deadlines)). Boot refuses a deadline that does not fit the claim its job runs under: `dreaming_scan` and `arc_rewrite` stay under `DREAMING_CLAIM_STALE_SECS`, and `view_extraction`, `activity_judge`, `world_director` and `world_stories_director` have fixed ceilings. The defaults always pass.
- **Decision rows:** `engine.companion_decision_events` takes one row for every 1:1 turn that gets past the offline and goodwill ghosts, with or without a judge prompt ([Model config → The judge's audit](model-config.md#the-judges-audit)). Nothing prunes the table, so its retention is the deployment's to manage.
- **OpenRouter attribution (optional):** declare a `headers` table under `[providers.openrouter]` in the model config — `HTTP-Referer` / `X-OpenRouter-Title` / `X-OpenRouter-Categories` — to add attribution headers to every outbound OpenRouter call so the deployment shows up on OpenRouter's app dashboard; leave the entry (or its `headers` key) absent to stay anonymous. See [Model config → Built-in endpoint overrides](model-config.md#built-in-endpoint-overrides-via-providersopenrouter). The old `OPENROUTER_APP_REFERER` / `OPENROUTER_APP_TITLE` / `OPENROUTER_APP_CATEGORIES` env vars are soft-deprecated: still-set values are silently ignored, never a boot error, and `OPENROUTER_BASE_URL` has been removed outright — override the endpoint URL via `[providers].openrouter.chat` / `.embeddings` instead.
- **Scene director and secretary (optional):** two model-config tasks, [`[tasks.pde_scene]`](model-config.md#taskspde_scene--the-scene-director-opt-in) and [`[tasks.scene_extraction]`](model-config.md#tasksscene_extraction--the-scene-secretary-opt-in), that keep where the character is; each is on when its block has a non-blank `filter_prompt`.
  - Migration `0092` creates their table, `engine.chat_scene_events`. Run `migrate` before starting the image that carries it, as after every upgrade: without the table, an image with either task on loses its rows with a warning, and, with the tasks on or off, the erase route fails after committing its tombstone (a repeat call once the table exists completes the erasure).
  - Migration `0093` creates `engine.chat_scene_state`, one row per persona instance holding her place and her last outfit. Chat turns read it with the two tasks on or off; pictures write her outfit to it, and the two tasks her place. Run `migrate` before starting the image that carries it: without the table, chat turns run without a carried place or outfit, a secretary row that has a place to store is lost, archiving a relationship fails, and the erase route fails after committing its tombstone (a repeat call once the table exists completes the erasure). See the [v2.9.5 migration guide](migrating/v2-9-5-turn-facts-and-scene-state.md).
  - Rolling the feature back is a config deploy that removes the two `filter_prompt`s; the table can stay.
- **Life events:** the events of a persona's day are rows of `engine.persona_events` ([life events and needs](life-events-needs.md)).
- **Migration `0117` (town reply targets):** run `migrate` before you start the image that carries it: it adds `reply_to_comment_id` to `engine.world_post_comments`, and the new image reads and writes it, so World Town fails on a schema without it. See [World system](world-system.md#the-town-sweeper).
- **Migration `0116` (town pictures and mentions):** run `migrate` before you start the image that carries it, whether or not you use [town pictures](world-system.md#pictures): it adds `with_image` and `image_request` to `engine.world_posts` and `mention_instance_id` to `engine.world_post_comments`, and the new image reads and writes them, so World Town fails on a schema without them. It also admits `world_post` as a `source` of `engine.chat_images_events`. See [the guide](migrating/v3-5-2-group-town-and-her-cycle.md).
- **Migration `0115` (group admins):** run `migrate` before you start the image that carries it: it adds `is_admin` to `engine.chat_session_members`, and the new image reads that column whenever it loads a group's members, a [group](group-chat.md) send included. See [the guide](migrating/v3-5-2-group-town-and-her-cycle.md).
- **Migration `0114` (a card's phases):** run `migrate` before you start the image that carries it: it adds one nullable column to `engine.persona_genomes`, and the new image names that column whenever it loads a persona. Send a card with `data.phases` or `spec_version` `"2.0"` only once no older image is serving. See [the guide](migrating/v3-5-card-2-0-phases.md).
- **Migration `0113` (event scripts):** run `migrate` before you start the image that carries it, whether or not you use the [event scriptwriter](model-config.md#tasksevent_script--the-event-scriptwriter-opt-in): without its two tables, archiving a relationship and erasing a user fail. Add the task's groups in a later deploy than the code. See [the guide](migrating/v3-5-event-scriptwriter.md).
- **Bring your own key (optional):** lets a downstream run an end user's reply on that end user's own endpoint and key; see [byok.md](byok.md).
  - `BYOK_CALLER_SECRET` turns it on: at least 32 bytes (shorter refuses boot), kept on the downstream's server and sent as `X-Byok-Caller-Secret`. Unset ⇒ every `byok` block gets `403 byok_forbidden`, unless a master secret (below) is set.
  - `BYOK_ALLOW_PRIVATE_NETWORK=true` lifts the address guard and allows `http` endpoints, for self-hosted networks and tests.
  - Before rolling the image back to a version without BYOK, drain the chat queue: an older engine ignores the `byok` marker on a queue row, so a BYOK turn it recovers is answered on the deployment's own chain whatever its `fallback_to_platform`.
- **Bring your own character (optional):** lets a downstream serve characters the engine never stores, one sealed card per request; see [byoc.md](byoc.md).
  - `BYOC_CALLER_SECRET` turns it on: at least 32 bytes (shorter refuses boot), kept on the downstream's server and sent as `X-Byoc-Caller-Secret`. Unset ⇒ the two key routes and every card-carrying request get `403 byoc_forbidden`, unless a master secret (below) is set.
  - The prompt log (`PROMPT_LOG_DIR`) and the image audit record a BYOC turn like any other, the card's text and `appearance` included, and the scene rows keep her name, gender, age and world setting; see [byoc.md](byoc.md#what-is-stored).
- **Caller secret gate (optional):** keeps end users who hold a JWT from calling the engine directly, past the downstream's own server.
  - `CALLER_SECRET` turns it on: one or more secrets, comma-separated, each at least 32 bytes (a shorter one, a value with no secret in it, or one that is not UTF-8 refuses boot), kept on the downstream's server and sent as `X-Caller-Secret` on every request to the bearer-authenticated routes (`/comp/*`, `/v2/comp/*`, `/bff/v1/*`, `/world/*`, `/persona/*`). Any one of the secrets admits. A request without a matching one gets `403 caller_forbidden` before its JWT is checked. `/healthz`, `/docs` and `/svc/v1/*` are not gated. BYOK and BYOC requests still need their own header as well. Unset ⇒ no gate.
  - Turning it on: deploy the downstream sending the header first (the engine ignores it while unset), then set `CALLER_SECRET` on the engine.
  - Rotating: add the new secret next to the old one on the engine (`CALLER_SECRET=old,new`), switch the downstream to the new one, then drop the old one from the engine. Each step changes the engine's env, so each needs a restart.
- **Master secrets (optional):** two keys that stand in for the feature secrets on this page (`CALLER_SECRET`, `BYOK_CALLER_SECRET`, `BYOC_CALLER_SECRET` and the four service secrets below). A master key is sent in the feature's own header, in place of its secret.
  - `SUPER_SECRET` is accepted everywhere a feature secret is, and turns every one of those features on by itself: with only `SUPER_SECRET` set, BYOK and BYOC are served and all four service sub-trees are mounted.
  - `ADMIN_SECRET` does the same for everything except user erase: it is refused on `POST /svc/v1/users/{user_id}/erase` and does not mount it. Give it to a server that should do everything but erase a user.
  - Each is one value of at least 32 bytes (shorter refuses boot). `ADMIN_SECRET` equal to `SUPER_SECRET` or to `USER_ERASE_SECRET` refuses boot.
  - The caller-secret gate stays governed by `CALLER_SECRET`: a master key does not turn it on, and passes it once it is on.
  - BYOC signs its init ticket with the key the caller presented, so create an instance with the same key that minted its ticket.
- **Service endpoints (optional):** `/svc/v1/*` is four sub-trees, each mounted only when its own secret, or a master secret that covers it, is set. Every secret is at least 32 bytes (shorter refuses boot), kept on the downstream's server and sent in the header named below. With neither ⇒ that sub-tree is not mounted; its paths answer like any other unknown path. Contracts in [API reference → Service endpoints](api-reference.md#service-endpoints).
  - `INSIGHTS_EXPORT_SECRET` (`x-insights-export-secret`) mounts `GET /svc/v1/memories/changes`, which hands a downstream service the extracted memories of the shared layer created since a keyset cursor so it can keep a read-only mirror, and `GET /svc/v1/insights/deletions`, the erased-user stream that such a mirror must read.
  - `VIEWS_EXPORT_SECRET` (`x-views-export-secret`) mounts `GET /svc/v1/views/changes`, the users' [views](insights.md) as a keyset stream, `GET /svc/v1/views/deletions`, the same erased-user stream for a views mirror, and `GET /svc/v1/bios/changes`, the users' [bios](insights.md#the-bio). Views hold political and religious positions, so they have a secret of their own; `SUPER_SECRET` and `ADMIN_SECRET` cover these routes, and a deployment with either set serves them without `VIEWS_EXPORT_SECRET`.
  - Either of the two export secrets also mounts `GET /svc/v1/rows/deletions`, the ids of single memories and views that are gone: the ones their owners deleted, the views the engine evicted or merged away, and the memories migration `0105` moved or deleted. A mirror of either stream must read it too. Either header opens it.
  - `USER_ERASE_SECRET` (`x-user-erase-secret`) mounts `POST /svc/v1/users/{user_id}/erase`, which deletes or blanks what the engine derived about a user ([what it leaves](insights.md#what-an-erase-leaves)). It works on a deployment that enables no export. Call it before deleting the user's sessions. The erasure is permanent: no view, memory, relationship scan, fame, stored place, stored outfit or voice bootstrap is written for the user afterwards, even from chat history the deployment keeps. A turn the user still sends is answered. What it writes on its own message row, such as the description of a picture they send when `[tasks.chat_vision]` is configured, is chat history: the erase does not touch `chat_messages`, and it goes when you delete the message or the session. A write in flight at the instant of the erase can still land, and a repeat call removes it ([Insights → Erasure](insights.md#erasure)).
  - `GENOME_WRITE_SECRET` (`x-genome-write-secret`) mounts `POST /svc/v1/genomes` and `PUT /svc/v1/genomes/{id}`, which create and overwrite a persona genome from an [eros-character](eros-character/eros-character-v2.0.md) card, so a downstream server that authors personas need not write `engine.persona_genomes` itself. The routes check no ownership: no user is on the request, and the caller does its own. They work on a deployment that enables no export and no erasure.
- **Health probe:** `GET /healthz` returns 200 with `{ status: "ok", service, version, timestamp }`. Wire this into your platform's health check.
- **OpenAPI / Scalar:** `GET /docs` serves a live Scalar reference. The raw OpenAPI JSON is not served over HTTP — dump it with the `print-openapi` subcommand.
- **Affinity for the frontend:** `GET /bff/v1/comp/affinity/{session_id}` returns the absolute vector refreshed at read time, and `.../event` returns the per-turn delta plus the post-turn state. `GET /bff/v1/comp/affinities/{user_id}` is the list form of the first — every companion's refreshed value in one paginated round trip, for a client rendering a conversation list. All three are JWT + ownership checked and always registered — the old `EXPOSE_AFFINITY_DEBUG` gate and the debug routes it hid are gone as of `v1.3.1`. See [migrating/v1-3-1-affinity-4-0.md](migrating/v1-3-1-affinity-4-0.md).
- **Logs:** `RUST_LOG=info` is the default. Set `RUST_LOG=debug,sqlx=warn` to see everything except SQLx query churn.
- **Cost:** the OSS deployment defaults to a fast, cheap model for chat and capable models for the background reading, which is the relationship scan and the views reader (see `examples/model_config.toml` for current defaults). A typical chat turn costs ≪ $0.001 in token spend, and each turn outside a date that has typed text and a reply adds a Voyage embedding call for its memory (~$0.000003). 10k chat turns costs single-digit dollars.

## Source

- `docker/Dockerfile` — multi-stage build (Rust 1.98 builder → debian:bookworm-slim runtime); the same artifact behind `ghcr.io/etherfunlab/eros-engine`
- `crates/eros-engine-server/src/main.rs` — subcommand dispatch (the six modes above)
- `crates/eros-engine-server/src/backfill.rs` — `backfill-dreaming` and `backfill-views`
- [`.env.example`](../.env.example) — operational env-var list (details in this guide)
