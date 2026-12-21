# Architecture

[English](architecture.md) · [中文](architecture.zh.md)

## Crates

```
┌─────────────────────────────┐
│ eros-engine-server          │   Axum HTTP, auth middleware,
│   ↓ depends on all three    │   pipeline wiring
├─────────────────────────────┤
│ eros-engine-llm             │   OpenRouter + Voyage clients,
│                             │   TOML model config
│ eros-engine-store           │   Postgres + pgvector repos,
│                             │   sqlx migrations
│   ↓ both depend only on     │
├─────────────────────────────┤
│ eros-engine-core            │   Pure domain — affinity, ghost,
│                             │   PDE, persona, types. Zero I/O.
└─────────────────────────────┘
```

The dependency graph is strictly downward — `core` doesn't know about `llm`, `llm` doesn't know about `store`, etc. This means:

- `core` is a regular Rust crate you can pull into any other project. No async, no Postgres, no HTTP. Test in milliseconds.
- `llm` and `store` are independent integrations. Swapping the embedder is a config change now — `[tasks.embedding]` can route to the built-in Voyage client, the built-in OpenRouter endpoint, or any `[providers].<name>.embeddings` URL — not a crate swap; swapping pgvector for another vector DB is still a `store` crate swap.
- `server` glues them together. If you don't want HTTP, depend on `core + llm + store` directly and embed the engine as a library.

## Pipeline

`pipeline::stream::run_stream(state: Arc<AppState>, user_msg: PersistedUserMessage, prefetched_persona: Option<CompanionPersona>)` orchestrates a single chat turn, returning an SSE frame stream:

```
load context           load persona via PersonaRepo
                       load_or_create Affinity → apply_time_decay
                       compute ConversationSignals
       │
       ▼
PDE decide             eros_engine_core::pde::decide(&input) → ActionPlan
                       (rules-based by default; opt-in LLM judge via
                        [tasks.pde_decision].filter_prompt, fail-open to
                        rule engine; the judge streams, so any reasoning its
                        model returns reaches the client as `reasoning`
                        frames; verdict audited to
                        companion_decision_events — payload = what the model
                        returned, inputs = the engine-computed state it saw;
                        the opt-in scene director, [tasks.pde_scene], runs
                        beside the judge and is joined before the reply path —
                        where she is this turn, audited to chat_scene_events;
                        her scene state, the place and outfit stored in
                        chat_scene_state, is read once before the director
                        starts)
       │
       ▼
turn facts             TurnFacts built once from the verdict, the director's
                       scene, the scene state and the turn's events: the one
                       set of facts the reply, the wardrobe steward, the image
                       composer and the scene secretary read
       │
       ▼
action dispatch        inline `match plan.action_type` in run_stream:
                       Ghost     → mark row ghosted + record_ghost (no chat call)
                       ProductQa → independent product-QA executor
                       else      → reply path builds ChatRequest
       │
       ▼
chat exec              if Some(req): state.openrouter.execute(req).await?
                       (reply_text_image: the wardrobe steward, when the
                        picture needs it, is asked first and awaited up to
                        2 s, so the reply reads the outfit the picture is
                        composed from; the image composer is tokio::spawn'ed
                        before the chat call and joined after the text reply
                        streams — the compose hop hides under the chat call;
                        a picture stores her outfit to chat_scene_state)
                       persist assistant message via ChatRepo
                       store the turn's scene to chat_scene_state before the
                       final frame
       │
       ▼
spawn post_process     tokio::spawn — runs concurrent with response return:
                       - affinity persist (LLM judge grades the turn →
                         engine grade pipeline → DB)
                       - memory   (Voyage embed → pgvector upsert)
                       - insight  (LLM extracts facts → human_facts ledger;
                         a scheduled rebuild derives the human_insights
                         profile from it, never per turn)
                       - character insight (LLM extracts facts about the AI
                         persona → character_insights UPSERT, experimental)
                       - user insight (LLM extracts facts about the real user,
                         scoped to this relationship → user_insights UPSERT,
                         experimental — NOT human_insights, not injected into
                         any prompt)
                       - scene secretary (opt-in [tasks.scene_extraction]:
                         LLM notes where she is now → chat_scene_events, and
                         the place to chat_scene_state in the same
                         transaction, read by the next turn)
                       - reaction (opt-in [tasks.chat_reaction]: on a dice
                         hit, LLM picks an emoji for the user's message →
                         that user row's reaction, read by the next turn)
                       (the seven run concurrently via tokio::join!)
                       - relationship scan: the turn counts toward its
                         relationship before the seven; once 20 turns wait,
                         the scan runs inline after them (dreaming)
```

**Group turns** (`pipeline::group::run_group_turn`) cast speakers through the `[tasks.group_director]` call and relay each through the same reply path; see [group-chat.md](group-chat.md).

**Ghost-streak reset** is handled by the orchestrator before spawning post-process: on Reply the streak is cleared in a single idempotent UPDATE; on Ghost the orchestrator calls `AffinityRepo::record_ghost` instead. The `persist_with_event` repo method itself never touches the streak.

**Offline.** While an offline life event of the persona is under way (`away_from_phone`, `busy`, `in_battle`, `napping`, the two gatherings, `having_sex`, a female persona's `out_shopping`, or a stored separation), a text turn without a user action or `image.force` ghosts before the PDE, unless the deployment turned ghosting off (`ghosting = false` in `[tasks.pde_decision]`): the row is marked ghosted and the ghost frames are yielded, and neither the judge nor `record_ghost` runs. Her night's sleep is not an offline event: a message sent while she is asleep wakes her, and the turn runs as any other. See [ghost-mechanics.md](ghost-mechanics.md#ghosting-the-engine-imposes).

**PDE action list.** The judge's (or rule engine's) per-turn action is one of
`reply_text` | `ghost` | `reply_image` | `reply_text_image` | `product_qa`.
Three of these are conditionally available: `reply_image` and
`reply_text_image` require **both** an `image` block on the request **and**
`[tasks.chat_image_prompt_compose]` configured — since the judge stopped
writing image-prompt seeds the composer is the only thing that can produce an
image prompt, so a missing composer task leaves image turns unavailable;
`product_qa` requires `[tasks.chat_product_qa]` configured (with the LLM PDE
enabled). Each degrades to `reply_text` when unavailable — never upgrades. On a turn that
carries a user action, `ghost` and `product_qa` also degrade to `reply_text`.
`product_qa` short-circuits the whole companion chain (no persona prompt, no
post-process): it routes to an independent product-QA executor instead of the
reply path. See [model-config.md](model-config.md) for the per-action
gates.

## Auth

Middleware (`auth::middleware::require_auth`) protects everything except `/healthz` (merged outside the layer), `/docs` (merged in `main.rs`), and `/svc/v1/*` (four sub-trees, each admitted by its own shared secret header and mounted only when that secret is set) — today that means `/comp/*`, `/v2/comp/*`, `/bff/v1/*`, `/world/*`, and `/persona/*`. The layer attaches to the merged sub-router in `routes/mod.rs`, not to a path prefix, which is why a new namespace (e.g. `/persona/*`) needs no extra auth wiring. It pulls the `Authorization: Bearer …` header, calls `state.auth.validate(token)`, and inserts an `AuthUser(user_id)` extension into the request. Every protected handler reads `Extension(AuthUser(user_id))`; `user_id` from request bodies is never trusted. A second layer on the same sub-router, `auth::middleware::require_caller_secret`, runs before it: when `CALLER_SECRET` is set, a request without a matching `x-caller-secret` header is refused with `403 caller_forbidden` and its JWT is never looked at; unset, the layer passes everything through.

The default validator is `SupabaseJwtValidator`; it dispatches per-token on the JWT `alg` header, preferring JWKS-based asymmetric verification (ES256/RS256/EdDSA) — the default since Supabase's 2025 JWT Signing Keys rollout — sourced from `SUPABASE_JWKS_URL` or derived from `SUPABASE_URL`, and falling back to legacy HS256 against `SUPABASE_JWT_SECRET` for projects that haven't migrated. Self-hosters with a different IdP implement the `AuthValidator` trait and inject their impl into `AppState.auth`.

## Data flow

```
Browser / mobile client
    │  Authorization: Bearer <Supabase JWT>
    ▼
eros-engine-server :8080
    │
    ├─► auth middleware → user_id from JWT claims
    │
    ├─► pipeline::stream::run_stream(state, user_msg)
    │       │
    │       └─► spawn post_process(state.clone(), …)
    │              │
    │              ▼
    ├─► routes::persona (/persona/{instance_id}/image/compose)
    │       └─► image-prompt composer LLM — audited to chat_images_events
    │           and llm_generations; no chat state, no affinity, no memory
    │
    └────────────► Postgres (`engine` schema)
                       chat_sessions / chat_messages / chat_session_members
                       companion_affinity / companion_affinity_events
                       companion_memories (vector(512))
                       relationship_scan_state / relationship_episodes /
                       relationship_arcs / relationship_journal /
                       relationship_scan_events
                       persona_genomes / persona_instances / persona_instance_items
                       human_facts / human_profile_state / human_insights
                       user_erasures
                       companion_decision_events
                       chat_images_events / chat_vision_events /
                       chat_video_events
                       chat_scene_events / chat_scene_state
                       llm_generations (every LLM call, audit)
```

The insight step records each turn's facts in a per-user ledger, and a scheduled profile rebuild (when 20 new facts have arrived, or after an idle period) derives the `human_insights` row from the ledger; see [insights.md](insights.md).

The post-process spawn returns `()` and is fire-and-forget by design — the user-facing response doesn't block on the affinity / memory / insight writes. If any of them fail, the chat reply still lands; failures are logged but not surfaced.

**`chat_messages.channel`**: `NULL` = normal text; `'voice'` = voice channel;
`'product_qa'` = out-of-character product answer — non-NULL rows are
excluded from short-term recall, conversation signals, affinity evaluation,
and insight extraction while staying fully visible on the live stream,
replay, and client history. The relationship scan (dreaming) is the
exception: it also reads `'voice'` rows by default, with the text rows of the
same relationship (opt out with `DREAMING_VOICE_DISABLED`), but still excludes
`'product_qa'`.

**Channel ownership is enforced on writes, both ways.** `companion_stream`
refuses a voice or group session, `voice` refuses a non-voice one, and the group
send route refuses a non-group one, each with `409 wrong_channel` before
persisting anything. Without that symmetry a text
turn could land in a voice conversation, and its `client_msg_id` could then
collide with the voice-turn lookups.

**A voice turn holds at most one assistant reply**, enforced by a partial
unique index on `(user_message_id) WHERE role='assistant' AND channel='voice'`
(`chat_messages_voice_assistant_reply_uidx`, in `0000_baseline.sql`). The text path has no such constraint — it legitimately
writes several assistant rows per user turn via `continues_from_message_id`.
The index exists because a voice turn has two possible writers: the streaming
generator, and the barge-in interrupt endpoint reporting what the client
actually played. They are ordered by a shared `FOR UPDATE` lock on the user
row, and `content` belongs to the interrupt while the audit column
(`generation_id` — the join key into `llm_generations`, which holds the model
and the spend) belongs to the generator. A user row
carrying `metadata.voice_interrupt` marks a turn the user deliberately cut
off — which is also what tells a retry apart from a repairable disconnect.
See [voice barge-in](superpowers/specs/2026-08-11-voice-barge-in-interrupt-design.md).

## Why pure-domain core

Two reasons:

1. **Reasoning load.** Affinity math, ghost decisions, and PDE rules are the load-bearing logic. Keeping them I/O-free means a 0-dep cargo test runs in 0ms and never flakes on network. The tests in `core` are the safety net for everything above. (The opt-in LLM judge layer lives in `server`, not `core`, so `core` stays zero-I/O.)
2. **Embeddability.** Anyone wanting to build a different product on top — journaling agent, language tutor, coaching companion — can pull in `core` without inheriting the HTTP shape, the Postgres schema, or the JWT auth. The 6-dim affinity model is the part most worth lifting; we made that easy.

## File structure

```
crates/
├── eros-engine-core/
│   └── src/
│       ├── affinity.rs       # 6-dim vector + grade pipeline + time decay + labels
│       ├── cycle.rs          # her 28-day cycle, derived from her event rows
│       ├── effects.rs        # lingering effects of an accepted give (curves + active_effects)
│       ├── events.rs         # life event categories, kinds and the two-stage draw
│       ├── ghost.rs          # score formula + 4-tier protection
│       ├── group.rs          # group director normalization, fallback cast, transcript roles
│       ├── drives.rs         # the dynamics of her needs and feelings: decay, what a message, a label and time do, the fold
│       ├── needs.rs          # her needs and feelings as levels, her habits, what a give, a gesture and an event do to her state
│       ├── pde.rs            # rules-based action decision
│       ├── persona.rs        # PersonaGenome + Instance + CompanionPersona
│       ├── relationship.rs   # relationship status, cold-war streaks, composed relation, ex relations
│       ├── scope.rs          # per-request injection scope (InsightMode / MemoryScope)
│       ├── sleep.rs          # when she sleeps: her six hours on the card's clock, the quiet half hour, a message that wakes her
│       ├── tone.rs           # the chat tone a turn draws (default / emotional / focused / erotic / mean / drowsy)
│       └── types.rs          # ActionType / Event / DecisionInput / ConversationSignals
├── eros-engine-llm/
│   └── src/
│       ├── openrouter.rs     # ChatRequest / ChatResponse / fallback retry
│       ├── voyage.rs         # 512-dim embeddings, fail-loud on empty key
│       └── model_config.rs   # TOML loader
├── eros-engine-store/
│   ├── migrations/           # 0000_baseline (the v2.3.1 schema) + increments
│   └── src/
│       ├── pool.rs           # PgPoolOptions builder
│       ├── chat.rs           # ChatRepo
│       ├── events.rs         # EventRepo (persona_events: life events under way, history, offline stretches, false alarms)
│       ├── group.rs          # GroupRepo (group sessions, membership, member reactions)
│       ├── life_choices.rs   # LifeChoiceRepo (the persona's life choices: rows, pending, resolve, streak anchor)
│       ├── activity.rs       # ActivityRepo (dates: opening one, the settlement claim, the date's transcript)
│       ├── affinity.rs       # AffinityRepo (persist_with_event, record_ghost, persist_life_choice_drop_in_tx, relationship status and cold war)
│       ├── memory.rs         # MemoryRepo (Profile/Relationship layers)
│       ├── insight.rs        # InsightEventRepo (human_insights_events audit rows)
│       ├── human_fact.rs     # HumanFactRepo (the user's fact ledger: dedup upsert, export keyset)
│       ├── profile_state.rs  # ProfileStateRepo (rebuild counter, due mark, claim tokens, outcomes)
│       ├── erasure.rs        # ErasureRepo (user erase, deletion stream)
│       ├── row_deletion.rs   # RowDeletionRepo (tombstones of single deleted memories and facts, their stream)
│       ├── human_insight.rs  # HumanInsightRepo (typed profile columns, full-row replace by the rebuild)
│       ├── character_insight.rs # CharacterInsightRepo + event/snapshot repos (AI character's profile, experimental)
│       ├── user_insight.rs   # UserInsightRepo + event/snapshot repos (the real user's per-relationship profile, experimental)
│       ├── scan_state.rs     # ScanStateRepo (relationship scan cursor, pending count, claims, backfill window)
│       ├── episode.rs        # EpisodeRepo (episode summaries, the scan's segment read)
│       ├── arc.rs            # ArcRepo (the relationship arc)
│       ├── journal.rs        # JournalRepo (dated moments; the engine-written rows)
│       ├── scan_event.rs     # ScanEventRepo (relationship_scan_events readout)
│       └── persona.rs        # PersonaRepo (upsert_genome for seeding; create_genome / update_genome for the genome routes)
└── eros-engine-server/
    └── src/
        ├── main.rs           # serve | migrate | seed-personas | print-openapi | backfill-dreaming subcommands
        ├── state.rs          # AppState (pool/auth/openrouter/embed/config)
        ├── error.rs          # AppError → axum IntoResponse
        ├── auth/             # AuthValidator trait + Supabase impl + middleware
        ├── pipeline/         # stream (run_stream) / group + group_director / reasoning_call / handlers / post_process / dreaming / …
        ├── prompt.rs         # system-prompt builder (affinity → directives)
        ├── routes/           # health / companion / companion_stream / companion_async / insight / image_edit / video_compose / voice / persona / session_open / session_events / session_effects / life_choices / activities / persona_items / user_rows / reaction / group / world_town / svc (service-to-service export, `/svc/v1/*`) / genomes (genome write, `/svc/v1/genomes`) / bff / dto / mod
        └── openapi.rs        # utoipa ApiDoc spec metadata
```

## Sub-pages

- [Affinity model](affinity-model.md) — 6 dimensions, graded write pipeline, time decay, relationship labels, relationship status and cold war
- [Ghost mechanics](ghost-mechanics.md) — score formula + protection rules + worked examples
- [Group chat](group-chat.md) — one user, up to seven personas, the director, the speaker relay
- [Life events and needs](life-events-needs.md) — the persona's needs and feelings, her sleep, the event draw, backgrounds, offline kinds, false alarms, the life choices and the cold war
- [Activities](activities.md) — a date as a sub-session: the invitation and its gate, date turns, what pauses, settlement, the memory it leaves
- [Memory layers](memory-layers.md) — profile vs relationship, Voyage, pgvector retrieval
- [Deploying](deploying.md) — Docker, bring-your-own Postgres / IdP
- [API reference](api-reference.md) — every `/comp/*` endpoint
