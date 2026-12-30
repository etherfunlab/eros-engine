-- SPDX-License-Identifier: AGPL-3.0-only
--
-- Baseline: the complete schema as of migration 0112 (engine v3.4, v3.4.1 and
-- v3.4.2), folding the v3.4 baseline and 0110_chat_turn_merge.sql through
-- 0112_life_choice_variant.sql into one file. Migrations 0113+ apply on top
-- of it unchanged.
--
-- Existing databases NEVER run this file: the engine's migrate entry
-- (eros_engine_store::migrate, the `eros-engine migrate` subcommand) first
-- collapses their _sqlx_migrations history — rows 0..112 become one version-0
-- row carrying this file's checksum — so sqlx sees it as already applied. A
-- database whose history stops before 0112 (older than v3.4.2) is refused
-- there.
--
-- The guard below only fires when raw sqlx is pointed at an existing
-- database, which is unsupported; it aborts before touching anything.
--
-- FROZEN: any byte change to this file breaks checksum validation at
-- version 0 for every existing database. Schema changes go in new
-- incremental migrations, never here.
--
-- Spec: docs/superpowers/specs/2026-12-30-v3-5-migration-baseline-design.md

DO $baseline_guard$
BEGIN
    IF to_regclass('engine.chat_messages') IS NOT NULL THEN
        RAISE EXCEPTION USING MESSAGE =
            'existing database: run migrations through eros-engine migrate '
            '(eros_engine_store::migrate), not raw sqlx against this directory';
    END IF;
END
$baseline_guard$;

--
-- PostgreSQL database dump
--


--
-- Name: engine; Type: SCHEMA; Schema: -; Owner: -
--

CREATE SCHEMA engine;


--
-- Name: vector; Type: EXTENSION; Schema: -; Owner: -
--

CREATE EXTENSION IF NOT EXISTS vector;


--
-- Name: EXTENSION vector; Type: COMMENT; Schema: -; Owner: -
--


--
-- Name: touch_world_worldviews(); Type: FUNCTION; Schema: engine; Owner: -
--

CREATE FUNCTION engine.touch_world_worldviews() RETURNS trigger
    LANGUAGE plpgsql
    SET search_path TO ''
    AS $$
BEGIN
    IF NEW.content IS DISTINCT FROM OLD.content THEN
        NEW.updated_at := clock_timestamp();
    END IF;
    RETURN NEW;
END
$$;


--
-- Name: activities; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.activities (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    session_id uuid NOT NULL,
    sub_session_id uuid NOT NULL,
    message_id uuid,
    event_id uuid,
    duration text NOT NULL,
    place text NOT NULL,
    content text NOT NULL,
    settle_claimed_at timestamp with time zone,
    settled_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT activities_duration_check CHECK ((duration = ANY (ARRAY['short'::text, 'mid'::text])))
);


--
-- Name: chat_images_events; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.chat_images_events (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    source text NOT NULL,
    user_id uuid NOT NULL,
    instance_id uuid,
    session_id uuid,
    status text NOT NULL,
    inputs jsonb NOT NULL,
    subject text,
    caption text,
    composed_prompt text,
    variant text,
    generation_id text,
    attempts smallint NOT NULL,
    last_failure text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    llm_attempts jsonb,
    gateway_errors jsonb,
    CONSTRAINT chat_images_events_source_check CHECK ((source = ANY (ARRAY['chat_reply_text_image'::text, 'chat_reply_image'::text, 'compose_endpoint'::text, 'compose_endpoint_stream'::text, 'image_edit'::text, 'event'::text]))),
    CONSTRAINT chat_images_events_status_check CHECK ((status = ANY (ARRAY['ok'::text, 'exhausted'::text, 'not_configured'::text])))
);


--
-- Name: chat_message_reactions; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.chat_message_reactions (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    message_id uuid NOT NULL,
    member_session_id uuid,
    emoji text NOT NULL,
    reacted_at timestamp with time zone NOT NULL
);


--
-- Name: chat_messages; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.chat_messages (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    session_id uuid NOT NULL,
    role text NOT NULL,
    content text NOT NULL,
    sent_at timestamp with time zone DEFAULT now() NOT NULL,
    client_msg_id text,
    ghost_decision boolean DEFAULT false NOT NULL,
    user_message_id uuid,
    continues_from_message_id uuid,
    truncated boolean DEFAULT false NOT NULL,
    generation_id text,
    assistant_action_type text,
    metadata jsonb,
    pre_filter_content text,
    filter_model text,
    filter_triggers jsonb,
    f_client_msg_id text,
    f_generation_id text,
    channel text,
    llm_attempts jsonb,
    gateway_errors jsonb,
    read_at timestamp with time zone,
    reaction text,
    reacted_at timestamp with time zone,
    speaker_session_id uuid,
    CONSTRAINT chat_messages_assistant_action_type_check CHECK (((assistant_action_type IS NULL) OR (assistant_action_type = ANY (ARRAY['reply'::text, 'proactive'::text])))),
    CONSTRAINT chat_messages_channel_check CHECK (((channel IS NULL) OR (channel = ANY (ARRAY['voice'::text, 'product_qa'::text])))),
    CONSTRAINT chat_messages_reaction_pair CHECK (((reaction IS NULL) = (reacted_at IS NULL))),
    CONSTRAINT chat_messages_role_check CHECK ((role = ANY (ARRAY['user'::text, 'assistant'::text, 'system_error'::text]))),
    CONSTRAINT chat_messages_speaker_assistant_only CHECK (((speaker_session_id IS NULL) OR (role = 'assistant'::text)))
);


--
-- Name: chat_scene_events; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.chat_scene_events (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    instance_id uuid NOT NULL,
    session_id uuid,
    message_id uuid,
    role text NOT NULL,
    status text NOT NULL,
    scene text,
    payload jsonb,
    generation_id text,
    llm_attempts jsonb,
    gateway_errors jsonb,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT chat_scene_events_role_check CHECK ((role = ANY (ARRAY['director'::text, 'secretary'::text]))),
    CONSTRAINT chat_scene_events_status_check CHECK ((status = ANY (ARRAY['ok'::text, 'exhausted'::text])))
);


--
-- Name: chat_scene_state; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.chat_scene_state (
    instance_id uuid NOT NULL,
    place text,
    place_at timestamp with time zone,
    place_turn_at timestamp with time zone,
    outfit text,
    outfit_source text,
    outfit_wear text,
    outfit_at timestamp with time zone,
    outfit_turn_at timestamp with time zone
);


--
-- Name: chat_session_members; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.chat_session_members (
    group_session_id uuid NOT NULL,
    member_session_id uuid NOT NULL,
    joined_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: chat_sessions; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.chat_sessions (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    instance_id uuid,
    is_converted boolean DEFAULT false NOT NULL,
    last_active_at timestamp with time zone DEFAULT now() NOT NULL,
    metadata jsonb DEFAULT '{}'::jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    classified_at timestamp with time zone,
    classification_claimed_at timestamp with time zone,
    channel text DEFAULT 'text'::text NOT NULL,
    archived boolean DEFAULT false NOT NULL,
    title text,
    CONSTRAINT chat_sessions_group_no_instance CHECK (((channel <> 'group'::text) OR (instance_id IS NULL))),
    CONSTRAINT chat_sessions_title_group_only CHECK (((title IS NULL) OR ((channel = 'group'::text) AND ((char_length(btrim(title)) >= 1) AND (char_length(btrim(title)) <= 64)))))
);


--
-- Name: chat_turn_queue; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.chat_turn_queue (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    session_id uuid NOT NULL,
    user_message_id uuid NOT NULL,
    user_id uuid NOT NULL,
    status text DEFAULT 'pending'::text NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    claimed_at timestamp with time zone,
    last_error text,
    params jsonb,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    merged_into uuid,
    CONSTRAINT chat_turn_queue_status_check CHECK ((status = ANY (ARRAY['pending'::text, 'claimed'::text, 'done'::text, 'failed'::text, 'merged'::text])))
);


--
-- Name: chat_video_events; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.chat_video_events (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    message_id uuid NOT NULL,
    status text NOT NULL,
    inputs jsonb NOT NULL,
    prompt text,
    generation_id text,
    attempts smallint DEFAULT 0 NOT NULL,
    last_failure text,
    llm_attempts jsonb,
    gateway_errors jsonb,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    finished_at timestamp with time zone,
    CONSTRAINT chat_video_events_status_check CHECK ((status = ANY (ARRAY['pending'::text, 'ok'::text, 'exhausted'::text])))
);


--
-- Name: chat_vision_events; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.chat_vision_events (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    session_id uuid,
    message_id uuid,
    status text NOT NULL,
    image_url text NOT NULL,
    vision jsonb,
    generation_id text,
    attempts smallint NOT NULL,
    last_failure text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    llm_attempts jsonb,
    gateway_errors jsonb,
    CONSTRAINT chat_vision_events_status_check CHECK ((status = ANY (ARRAY['ok'::text, 'exhausted'::text, 'not_configured'::text])))
);


--
-- Name: companion_affinity; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.companion_affinity (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    session_id uuid NOT NULL,
    user_id uuid NOT NULL,
    instance_id uuid NOT NULL,
    warmth double precision DEFAULT ((1.0 / 3.0) * ((1)::numeric - ((0.35 * 10.0) / 13.0))) NOT NULL,
    trust double precision DEFAULT 0.0 NOT NULL,
    intrigue double precision DEFAULT 0.0 NOT NULL,
    intimacy double precision DEFAULT 0.0 NOT NULL,
    patience double precision DEFAULT ((1.0 / 3.0) * ((1)::numeric - ((0.35 * 10.0) / 13.0))) NOT NULL,
    tension double precision DEFAULT 0.0 NOT NULL,
    ghost_streak integer DEFAULT 0 NOT NULL,
    last_ghost_at timestamp with time zone,
    total_ghosts integer DEFAULT 0 NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    pending_deltas jsonb,
    warmth_grade smallint DEFAULT 2 NOT NULL,
    patience_grade smallint DEFAULT 2 NOT NULL,
    bond_tier smallint DEFAULT 1 NOT NULL,
    chem_tier smallint DEFAULT 1 NOT NULL,
    feeling_clause text,
    feeling_clause_at timestamp with time zone,
    relationship_status text DEFAULT 'none'::text NOT NULL,
    cold_war_since timestamp with time zone,
    bond double precision GENERATED ALWAYS AS (LEAST((1)::double precision, GREATEST(('-0.62'::numeric)::double precision, ((trust + intrigue) / (2)::double precision)))) STORED,
    chemistry double precision GENERATED ALWAYS AS (LEAST((1)::double precision, GREATEST(('-0.35'::numeric)::double precision, ((intimacy + tension) / (2)::double precision)))) STORED,
    goodwill double precision DEFAULT 0 NOT NULL,
    CONSTRAINT companion_affinity_goodwill_range CHECK (((goodwill >= ('-1'::integer)::double precision) AND (goodwill <= (1)::double precision))),
    CONSTRAINT companion_affinity_patience_grade_range CHECK (((patience_grade >= 1) AND (patience_grade <= 3))),
    CONSTRAINT companion_affinity_relationship_status_check CHECK ((relationship_status = ANY (ARRAY['none'::text, 'dating'::text, 'partner'::text, 'peer'::text, 'fwb'::text, 'situationship'::text, 'engaged'::text, 'ex'::text]))),
    CONSTRAINT companion_affinity_warmth_grade_range CHECK (((warmth_grade >= 1) AND (warmth_grade <= 3)))
);


--
-- Name: COLUMN companion_affinity.goodwill; Type: COMMENT; Schema: engine; Owner: -
--

COMMENT ON COLUMN engine.companion_affinity.goodwill IS 'What she makes of the user as a person, -1..=1: up 0.01 on a judged warmth level 3, down 0.05 on a judged patience level 1.';


--
-- Name: companion_affinity_events; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.companion_affinity_events (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    affinity_id uuid NOT NULL,
    event_type text NOT NULL,
    deltas jsonb DEFAULT '{}'::jsonb NOT NULL,
    context jsonb DEFAULT '{}'::jsonb,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    effective_deltas jsonb,
    generation_id text,
    label_changes jsonb,
    effective_line_deltas jsonb,
    state_before jsonb,
    state_after jsonb,
    llm_attempts jsonb,
    gateway_errors jsonb,
    user_message_id uuid
);


--
-- Name: companion_decision_events; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.companion_decision_events (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    run_id uuid NOT NULL,
    user_id uuid NOT NULL,
    session_id uuid,
    message_id uuid,
    status text NOT NULL,
    action text,
    proposed_action text,
    payload jsonb,
    generation_id text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    inputs jsonb,
    llm_attempts jsonb,
    gateway_errors jsonb,
    CONSTRAINT companion_decision_events_status_check CHECK ((status = ANY (ARRAY['ok'::text, 'empty'::text, 'parse_error'::text, 'timeout'::text, 'error'::text, 'upstream_error'::text, 'gateway_error'::text, 'not_asked'::text])))
);


--
-- Name: companion_memories; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.companion_memories (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    session_id uuid NOT NULL,
    user_id uuid NOT NULL,
    instance_id uuid,
    content text NOT NULL,
    embedding vector(512) NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    category text,
    metadata jsonb
);


--
-- Name: error_handling_config; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.error_handling_config (
    kind text NOT NULL,
    payload jsonb NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: life_choices; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.life_choices (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    session_id uuid NOT NULL,
    kind text NOT NULL,
    status text DEFAULT 'pending'::text NOT NULL,
    tier_gap smallint,
    asked_at timestamp with time zone NOT NULL,
    resolved_at timestamp with time zone,
    message_id uuid,
    event_id uuid,
    variant text,
    CONSTRAINT life_choices_tier_gap_kind CHECK (((kind = 'ask_for_space'::text) = (tier_gap IS NOT NULL))),
    CONSTRAINT life_choices_variant_check CHECK (((variant IS NULL) OR ((kind = 'sleep_together'::text) AND (variant = ANY (ARRAY['unprotected'::text, 'angry'::text])))))
);


--
-- Name: llm_generations; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.llm_generations (
    generation_id text NOT NULL,
    session_id uuid,
    task text NOT NULL,
    model text,
    usage jsonb,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    served_model text,
    first_token_ms integer,
    duration_ms integer
);


--
-- Name: COLUMN llm_generations.served_model; Type: COMMENT; Schema: engine; Owner: -
--

COMMENT ON COLUMN engine.llm_generations.served_model IS 'The model of the response as the provider named it; NULL when it named none.';


--
-- Name: persona_events; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.persona_events (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    instance_id uuid NOT NULL,
    session_id uuid,
    event_key text NOT NULL,
    kind text NOT NULL,
    started_at timestamp with time zone NOT NULL,
    ends_at timestamp with time zone NOT NULL,
    message_id uuid,
    CONSTRAINT persona_events_check CHECK ((ends_at > started_at))
);


--
-- Name: persona_friths; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.persona_friths (
    a_instance_id uuid NOT NULL,
    b_instance_id uuid NOT NULL,
    content text NOT NULL,
    kin boolean DEFAULT false NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT persona_friths_content_length CHECK (((char_length(content) >= 1) AND (char_length(content) <= 200))),
    CONSTRAINT persona_friths_ordered CHECK ((a_instance_id < b_instance_id))
);


--
-- Name: persona_genomes; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.persona_genomes (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    name text NOT NULL,
    system_prompt text NOT NULL,
    tip_personality text,
    art_metadata jsonb DEFAULT '{}'::jsonb NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: persona_instance_items; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.persona_instance_items (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    instance_id uuid NOT NULL,
    kind text NOT NULL,
    name text NOT NULL,
    source text NOT NULL,
    user_message_id uuid,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT persona_instance_items_kind_check CHECK ((kind = ANY (ARRAY['item'::text, 'clothing'::text]))),
    CONSTRAINT persona_instance_items_source_check CHECK ((source = ANY (ARRAY['gift'::text, 'caller'::text])))
);


--
-- Name: persona_instances; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.persona_instances (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    genome_id uuid,
    owner_uid uuid NOT NULL,
    status text DEFAULT 'active'::text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    byoc_key bytea,
    CONSTRAINT persona_instances_byoc_key_len_chk CHECK (((byoc_key IS NULL) OR (octet_length(byoc_key) = 32))),
    CONSTRAINT persona_instances_kind_chk CHECK (((genome_id IS NULL) <> (byoc_key IS NULL)))
);


--
-- Name: persona_philia_events; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.persona_philia_events (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    a_instance_id uuid NOT NULL,
    b_instance_id uuid NOT NULL,
    content text,
    verdict jsonb NOT NULL,
    state_before jsonb,
    state_after jsonb NOT NULL,
    generation_id text,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: persona_philias; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.persona_philias (
    a_instance_id uuid NOT NULL,
    b_instance_id uuid NOT NULL,
    ab_trust double precision DEFAULT 0 NOT NULL,
    ab_intrigue double precision DEFAULT 0 NOT NULL,
    ab_intimacy double precision DEFAULT 0 NOT NULL,
    ab_tension double precision DEFAULT 0 NOT NULL,
    ba_trust double precision DEFAULT 0 NOT NULL,
    ba_intrigue double precision DEFAULT 0 NOT NULL,
    ba_intimacy double precision DEFAULT 0 NOT NULL,
    ba_tension double precision DEFAULT 0 NOT NULL,
    status text DEFAULT 'none'::text NOT NULL,
    cold_war_since timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT persona_philias_ordered CHECK ((a_instance_id < b_instance_id))
);


--
-- Name: persona_story_events; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.persona_story_events (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    owner_uid uuid NOT NULL,
    instance_id uuid NOT NULL,
    category text NOT NULL,
    content text NOT NULL,
    story_date date NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: persona_story_insights; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.persona_story_insights (
    instance_id uuid NOT NULL,
    owner_uid uuid NOT NULL,
    city text,
    location text,
    hometown text,
    nationality text,
    occupation text,
    mbti_guess text,
    love_values text,
    emotional_needs text,
    life_rhythm text,
    education text,
    family text,
    relationship_history text,
    social_pattern text,
    future_plans text,
    finance_status text,
    interests text[] DEFAULT '{}'::text[] NOT NULL,
    personality_traits text[] DEFAULT '{}'::text[] NOT NULL,
    preferred_gender text,
    age_min integer,
    age_max integer,
    deal_breakers text[] DEFAULT '{}'::text[] NOT NULL,
    work_history text,
    romance_history text,
    family_of_origin text,
    user_relationship text,
    digest text DEFAULT ''::text NOT NULL,
    insight_version integer DEFAULT 1 NOT NULL,
    last_run_at timestamp with time zone,
    claimed_at timestamp with time zone,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    failed_rounds integer DEFAULT 0 NOT NULL,
    retry_after timestamp with time zone
);


--
-- Name: persona_story_memories; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.persona_story_memories (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    owner_uid uuid NOT NULL,
    instance_id uuid NOT NULL,
    event_id uuid NOT NULL,
    content text NOT NULL,
    embedding vector(512) NOT NULL,
    story_date date NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: relationship_arcs; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.relationship_arcs (
    instance_id uuid NOT NULL,
    opening text NOT NULL,
    arc text NOT NULL,
    previous_arc text,
    folded_through timestamp with time zone NOT NULL,
    generation_id text,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: relationship_episodes; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.relationship_episodes (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    instance_id uuid NOT NULL,
    summary text NOT NULL,
    started_at timestamp with time zone NOT NULL,
    ended_at timestamp with time zone NOT NULL,
    first_message_id uuid,
    last_message_id uuid,
    folded boolean DEFAULT false NOT NULL,
    generation_id text,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: relationship_journal; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.relationship_journal (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    instance_id uuid NOT NULL,
    occurred_on date NOT NULL,
    kind text NOT NULL,
    realm text NOT NULL,
    summary text NOT NULL,
    source text NOT NULL,
    message_id uuid,
    affinity_event_id uuid,
    dedup_key text,
    due_on date,
    recurrence text NOT NULL,
    embedding vector(512),
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT relationship_journal_realm_check CHECK ((realm = ANY (ARRAY['real'::text, 'roleplay'::text]))),
    CONSTRAINT relationship_journal_recurrence_check CHECK ((recurrence = ANY (ARRAY['none'::text, 'monthly_then_yearly'::text, 'on_due'::text]))),
    CONSTRAINT relationship_journal_source_check CHECK ((source = ANY (ARRAY['llm'::text, 'engine'::text])))
);


--
-- Name: relationship_scan_events; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.relationship_scan_events (
    id bigint NOT NULL,
    instance_id uuid,
    kind text NOT NULL,
    status text NOT NULL,
    model text,
    served_fallback boolean DEFAULT false NOT NULL,
    rows_covered integer DEFAULT 0 NOT NULL,
    memories_written integer DEFAULT 0 NOT NULL,
    episode_written boolean DEFAULT false NOT NULL,
    journal_written integer DEFAULT 0 NOT NULL,
    generation_id text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    reject text,
    CONSTRAINT relationship_scan_events_kind_check CHECK ((kind = ANY (ARRAY['scan'::text, 'arc'::text, 'backfill'::text]))),
    CONSTRAINT relationship_scan_events_status_check CHECK ((status = ANY (ARRAY['ok'::text, 'empty'::text, 'parse_error'::text, 'rejected'::text, 'failed'::text])))
);


--
-- Name: COLUMN relationship_scan_events.reject; Type: COMMENT; Schema: engine; Owner: -
--

COMMENT ON COLUMN engine.relationship_scan_events.reject IS 'Why the engine''s guard refused an arc rewrite in this run (too_long, shrunk, opening_missing, opening_too_long); null when it refused nothing.';


--
-- Name: relationship_scan_events_id_seq; Type: SEQUENCE; Schema: engine; Owner: -
--

CREATE SEQUENCE engine.relationship_scan_events_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;


--
-- Name: relationship_scan_events_id_seq; Type: SEQUENCE OWNED BY; Schema: engine; Owner: -
--

ALTER SEQUENCE engine.relationship_scan_events_id_seq OWNED BY engine.relationship_scan_events.id;


--
-- Name: relationship_scan_state; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.relationship_scan_state (
    instance_id uuid NOT NULL,
    scanned_through_at timestamp with time zone NOT NULL,
    live_from_at timestamp with time zone NOT NULL,
    pending_turns integer DEFAULT 0 NOT NULL,
    last_turn_at timestamp with time zone,
    last_scanned_at timestamp with time zone,
    scan_failures integer DEFAULT 0 NOT NULL,
    claimed_at timestamp with time zone,
    user_timezone text,
    episodes_since_arc integer DEFAULT 0 NOT NULL,
    arc_failures integer DEFAULT 0 NOT NULL,
    backfilled_through_at timestamp with time zone
);


--
-- Name: row_deletions; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.row_deletions (
    kind text NOT NULL,
    id uuid NOT NULL,
    deleted_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT row_deletions_kind_check CHECK ((kind = ANY (ARRAY['memory'::text, 'view'::text])))
);


--
-- Name: user_erasures; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.user_erasures (
    user_id uuid NOT NULL,
    erased_at timestamp with time zone NOT NULL
);


--
-- Name: user_metadata; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.user_metadata (
    user_id uuid NOT NULL,
    fame double precision DEFAULT 0 NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    views_read_through timestamp with time zone,
    views_claimed_at timestamp with time zone,
    views_failures smallint DEFAULT 0 NOT NULL,
    views_presses_after timestamp with time zone,
    bio text,
    bio_sources text,
    bio_changed_at timestamp with time zone,
    bio_tried_at timestamp with time zone,
    CONSTRAINT user_metadata_fame_range CHECK (((fame >= ('-1'::integer)::double precision) AND (fame <= (1)::double precision)))
);


--
-- Name: TABLE user_metadata; Type: COMMENT; Schema: engine; Owner: -
--

COMMENT ON TABLE engine.user_metadata IS 'One row per user: the home of the facts the engine keeps per user. One typed column per fact; user_id has no foreign key.';


--
-- Name: COLUMN user_metadata.fame; Type: COMMENT; Schema: engine; Owner: -
--

COMMENT ON COLUMN engine.user_metadata.fame IS 'How well the user is received across every persona, -1..=1: it moves with the answers their actions are stored with (accept up by tier, refuse down 0.01). No decay.';


--
-- Name: user_view_evidence; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.user_view_evidence (
    view_id uuid NOT NULL,
    message_id uuid NOT NULL,
    stance text NOT NULL,
    strength text NOT NULL,
    CONSTRAINT user_view_evidence_stance_check CHECK ((stance = ANY (ARRAY['support'::text, 'oppose'::text]))),
    CONSTRAINT user_view_evidence_strength_check CHECK ((strength = ANY (ARRAY['weak'::text, 'strong'::text, 'stated'::text])))
);


--
-- Name: user_views; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.user_views (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    user_id uuid NOT NULL,
    category text NOT NULL,
    statement text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT user_views_category_check CHECK ((category = ANY (ARRAY['values'::text, 'love'::text, 'life'::text, 'friendship'::text, 'world'::text, 'kink'::text, 'taste'::text])))
);


--
-- Name: view_extraction_events; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.view_extraction_events (
    id bigint NOT NULL,
    run_id uuid NOT NULL,
    kind text NOT NULL,
    status text NOT NULL,
    first_message_id uuid,
    last_message_id uuid,
    lines integer NOT NULL,
    applied jsonb NOT NULL,
    rejected jsonb NOT NULL,
    evicted integer DEFAULT 0 NOT NULL,
    generation_id text,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT view_extraction_events_kind_check CHECK ((kind = ANY (ARRAY['run'::text, 'backfill'::text]))),
    CONSTRAINT view_extraction_events_status_check CHECK ((status = ANY (ARRAY['ok'::text, 'empty'::text, 'parse_error'::text, 'failed'::text])))
);


--
-- Name: view_extraction_events_id_seq; Type: SEQUENCE; Schema: engine; Owner: -
--

ALTER TABLE engine.view_extraction_events ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME engine.view_extraction_events_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);


--
-- Name: world_enrollments; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.world_enrollments (
    owner_uid uuid NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    town_enabled boolean DEFAULT false NOT NULL,
    stories_enabled boolean DEFAULT false NOT NULL
);


--
-- Name: world_memories; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.world_memories (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    owner_uid uuid NOT NULL,
    instance_id uuid NOT NULL,
    content text NOT NULL,
    embedding vector(512) NOT NULL,
    script_date date NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL
);


--
-- Name: world_post_comments; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.world_post_comments (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    post_id uuid NOT NULL,
    author_instance_id uuid,
    source text,
    content text NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT world_post_comments_check CHECK (((author_instance_id IS NULL) = (source IS NULL))),
    CONSTRAINT world_post_comments_source_check CHECK ((source = ANY (ARRAY['round'::text, 'reply'::text])))
);


--
-- Name: world_posts; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.world_posts (
    id uuid DEFAULT gen_random_uuid() NOT NULL,
    owner_uid uuid NOT NULL,
    instance_id uuid NOT NULL,
    content text NOT NULL,
    scheduled_at timestamp with time zone NOT NULL,
    published_at timestamp with time zone,
    last_reply_at timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_user_comment_at timestamp with time zone
);


--
-- Name: world_states; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.world_states (
    owner_uid uuid NOT NULL,
    seed jsonb NOT NULL,
    digests jsonb NOT NULL,
    seed_version integer DEFAULT 1 NOT NULL,
    last_run_at timestamp with time zone,
    claimed_at timestamp with time zone,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    last_comment_round_at timestamp with time zone,
    worldview_hash text,
    worldview_set_at timestamp with time zone,
    failed_rounds integer DEFAULT 0 NOT NULL,
    retry_after timestamp with time zone
);


--
-- Name: world_worldviews; Type: TABLE; Schema: engine; Owner: -
--

CREATE TABLE engine.world_worldviews (
    owner_uid uuid NOT NULL,
    content text NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT worldview_content_len CHECK (((char_length(content) >= 1) AND (char_length(content) <= 10000)))
);


--
-- Name: relationship_scan_events id; Type: DEFAULT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.relationship_scan_events ALTER COLUMN id SET DEFAULT nextval('engine.relationship_scan_events_id_seq'::regclass);


--
-- Name: activities activities_message_id_key; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.activities
    ADD CONSTRAINT activities_message_id_key UNIQUE (message_id);


--
-- Name: activities activities_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.activities
    ADD CONSTRAINT activities_pkey PRIMARY KEY (id);


--
-- Name: activities activities_sub_session_id_key; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.activities
    ADD CONSTRAINT activities_sub_session_id_key UNIQUE (sub_session_id);


--
-- Name: chat_images_events chat_images_events_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_images_events
    ADD CONSTRAINT chat_images_events_pkey PRIMARY KEY (id);


--
-- Name: chat_message_reactions chat_message_reactions_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_message_reactions
    ADD CONSTRAINT chat_message_reactions_pkey PRIMARY KEY (id);


--
-- Name: chat_messages chat_messages_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_messages
    ADD CONSTRAINT chat_messages_pkey PRIMARY KEY (id);


--
-- Name: chat_scene_events chat_scene_events_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_scene_events
    ADD CONSTRAINT chat_scene_events_pkey PRIMARY KEY (id);


--
-- Name: chat_scene_state chat_scene_state_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_scene_state
    ADD CONSTRAINT chat_scene_state_pkey PRIMARY KEY (instance_id);


--
-- Name: chat_session_members chat_session_members_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_session_members
    ADD CONSTRAINT chat_session_members_pkey PRIMARY KEY (group_session_id, member_session_id);


--
-- Name: chat_sessions chat_sessions_channel_check; Type: CHECK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE engine.chat_sessions
    ADD CONSTRAINT chat_sessions_channel_check CHECK ((channel = ANY (ARRAY['text'::text, 'voice'::text, 'group'::text, 'activity'::text]))) NOT VALID;


--
-- Name: chat_sessions chat_sessions_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_sessions
    ADD CONSTRAINT chat_sessions_pkey PRIMARY KEY (id);


--
-- Name: chat_turn_queue chat_turn_queue_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_turn_queue
    ADD CONSTRAINT chat_turn_queue_pkey PRIMARY KEY (id);


--
-- Name: chat_turn_queue chat_turn_queue_user_message_id_key; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_turn_queue
    ADD CONSTRAINT chat_turn_queue_user_message_id_key UNIQUE (user_message_id);


--
-- Name: chat_video_events chat_video_events_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_video_events
    ADD CONSTRAINT chat_video_events_pkey PRIMARY KEY (id);


--
-- Name: chat_vision_events chat_vision_events_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_vision_events
    ADD CONSTRAINT chat_vision_events_pkey PRIMARY KEY (id);


--
-- Name: companion_affinity_events companion_affinity_events_event_type_check; Type: CHECK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE engine.companion_affinity_events
    ADD CONSTRAINT companion_affinity_events_event_type_check CHECK ((event_type = ANY (ARRAY['message'::text, 'ghost'::text, 'gift'::text, 'proactive'::text, 'time_decay'::text, 'life_choice'::text, 'activity'::text, 'relationship'::text]))) NOT VALID;


--
-- Name: companion_affinity_events companion_affinity_events_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.companion_affinity_events
    ADD CONSTRAINT companion_affinity_events_pkey PRIMARY KEY (id);


--
-- Name: companion_affinity companion_affinity_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.companion_affinity
    ADD CONSTRAINT companion_affinity_pkey PRIMARY KEY (id);


--
-- Name: companion_affinity companion_affinity_session_id_key; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.companion_affinity
    ADD CONSTRAINT companion_affinity_session_id_key UNIQUE (session_id);


--
-- Name: companion_decision_events companion_decision_events_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.companion_decision_events
    ADD CONSTRAINT companion_decision_events_pkey PRIMARY KEY (id);


--
-- Name: companion_memories companion_memories_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.companion_memories
    ADD CONSTRAINT companion_memories_pkey PRIMARY KEY (id);


--
-- Name: error_handling_config error_handling_config_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.error_handling_config
    ADD CONSTRAINT error_handling_config_pkey PRIMARY KEY (kind);


--
-- Name: life_choices life_choices_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.life_choices
    ADD CONSTRAINT life_choices_pkey PRIMARY KEY (id);


--
-- Name: llm_generations llm_generations_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.llm_generations
    ADD CONSTRAINT llm_generations_pkey PRIMARY KEY (generation_id);


--
-- Name: persona_events persona_events_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_events
    ADD CONSTRAINT persona_events_pkey PRIMARY KEY (id);


--
-- Name: persona_friths persona_friths_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_friths
    ADD CONSTRAINT persona_friths_pkey PRIMARY KEY (a_instance_id, b_instance_id);


--
-- Name: persona_genomes persona_genomes_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_genomes
    ADD CONSTRAINT persona_genomes_pkey PRIMARY KEY (id);


--
-- Name: persona_instance_items persona_instance_items_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_instance_items
    ADD CONSTRAINT persona_instance_items_pkey PRIMARY KEY (id);


--
-- Name: persona_instances persona_instances_genome_id_owner_uid_key; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_instances
    ADD CONSTRAINT persona_instances_genome_id_owner_uid_key UNIQUE (genome_id, owner_uid);


--
-- Name: persona_instances persona_instances_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_instances
    ADD CONSTRAINT persona_instances_pkey PRIMARY KEY (id);


--
-- Name: persona_philia_events persona_philia_events_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_philia_events
    ADD CONSTRAINT persona_philia_events_pkey PRIMARY KEY (id);


--
-- Name: persona_philias persona_philias_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_philias
    ADD CONSTRAINT persona_philias_pkey PRIMARY KEY (a_instance_id, b_instance_id);


--
-- Name: persona_story_events persona_story_events_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_story_events
    ADD CONSTRAINT persona_story_events_pkey PRIMARY KEY (id);


--
-- Name: persona_story_insights persona_story_insights_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_story_insights
    ADD CONSTRAINT persona_story_insights_pkey PRIMARY KEY (instance_id);


--
-- Name: persona_story_memories persona_story_memories_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_story_memories
    ADD CONSTRAINT persona_story_memories_pkey PRIMARY KEY (id);


--
-- Name: relationship_arcs relationship_arcs_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.relationship_arcs
    ADD CONSTRAINT relationship_arcs_pkey PRIMARY KEY (instance_id);


--
-- Name: relationship_episodes relationship_episodes_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.relationship_episodes
    ADD CONSTRAINT relationship_episodes_pkey PRIMARY KEY (id);


--
-- Name: relationship_journal relationship_journal_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.relationship_journal
    ADD CONSTRAINT relationship_journal_pkey PRIMARY KEY (id);


--
-- Name: relationship_scan_events relationship_scan_events_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.relationship_scan_events
    ADD CONSTRAINT relationship_scan_events_pkey PRIMARY KEY (id);


--
-- Name: relationship_scan_state relationship_scan_state_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.relationship_scan_state
    ADD CONSTRAINT relationship_scan_state_pkey PRIMARY KEY (instance_id);


--
-- Name: row_deletions row_deletions_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.row_deletions
    ADD CONSTRAINT row_deletions_pkey PRIMARY KEY (kind, id);


--
-- Name: user_erasures user_erasures_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.user_erasures
    ADD CONSTRAINT user_erasures_pkey PRIMARY KEY (user_id);


--
-- Name: user_metadata user_metadata_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.user_metadata
    ADD CONSTRAINT user_metadata_pkey PRIMARY KEY (user_id);


--
-- Name: user_view_evidence user_view_evidence_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.user_view_evidence
    ADD CONSTRAINT user_view_evidence_pkey PRIMARY KEY (view_id, message_id, stance);


--
-- Name: user_views user_views_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.user_views
    ADD CONSTRAINT user_views_pkey PRIMARY KEY (id);


--
-- Name: view_extraction_events view_extraction_events_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.view_extraction_events
    ADD CONSTRAINT view_extraction_events_pkey PRIMARY KEY (id);


--
-- Name: world_enrollments world_enrollments_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.world_enrollments
    ADD CONSTRAINT world_enrollments_pkey PRIMARY KEY (owner_uid);


--
-- Name: world_memories world_memories_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.world_memories
    ADD CONSTRAINT world_memories_pkey PRIMARY KEY (id);


--
-- Name: world_post_comments world_post_comments_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.world_post_comments
    ADD CONSTRAINT world_post_comments_pkey PRIMARY KEY (id);


--
-- Name: world_posts world_posts_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.world_posts
    ADD CONSTRAINT world_posts_pkey PRIMARY KEY (id);


--
-- Name: world_states world_states_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.world_states
    ADD CONSTRAINT world_states_pkey PRIMARY KEY (owner_uid);


--
-- Name: world_worldviews world_worldviews_pkey; Type: CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.world_worldviews
    ADD CONSTRAINT world_worldviews_pkey PRIMARY KEY (owner_uid);


--
-- Name: chat_message_reactions_member_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX chat_message_reactions_member_idx ON engine.chat_message_reactions USING btree (member_session_id) WHERE (member_session_id IS NOT NULL);


--
-- Name: chat_message_reactions_message_member_key; Type: INDEX; Schema: engine; Owner: -
--

CREATE UNIQUE INDEX chat_message_reactions_message_member_key ON engine.chat_message_reactions USING btree (message_id, member_session_id);


--
-- Name: chat_messages_client_msg_id_uidx; Type: INDEX; Schema: engine; Owner: -
--

CREATE UNIQUE INDEX chat_messages_client_msg_id_uidx ON engine.chat_messages USING btree (session_id, client_msg_id) WHERE (client_msg_id IS NOT NULL);


--
-- Name: chat_messages_f_client_msg_id_uidx; Type: INDEX; Schema: engine; Owner: -
--

CREATE UNIQUE INDEX chat_messages_f_client_msg_id_uidx ON engine.chat_messages USING btree (session_id, f_client_msg_id) WHERE (f_client_msg_id IS NOT NULL);


--
-- Name: chat_messages_needs_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX chat_messages_needs_idx ON engine.chat_messages USING btree (session_id, sent_at DESC) WHERE ((role = 'user'::text) AND (metadata ? 'needs'::text));


--
-- Name: chat_messages_proactive_day_uidx; Type: INDEX; Schema: engine; Owner: -
--

CREATE UNIQUE INDEX chat_messages_proactive_day_uidx ON engine.chat_messages USING btree (session_id, ((metadata ->> 'local_date'::text))) WHERE (assistant_action_type = 'proactive'::text);


--
-- Name: chat_messages_proactive_open_key_uidx; Type: INDEX; Schema: engine; Owner: -
--

CREATE UNIQUE INDEX chat_messages_proactive_open_key_uidx ON engine.chat_messages USING btree (session_id, ((metadata ->> 'open_key'::text))) WHERE (assistant_action_type = 'proactive'::text);


--
-- Name: chat_messages_speaker_session_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX chat_messages_speaker_session_idx ON engine.chat_messages USING btree (speaker_session_id) WHERE (speaker_session_id IS NOT NULL);


--
-- Name: chat_messages_user_message_id_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX chat_messages_user_message_id_idx ON engine.chat_messages USING btree (user_message_id) WHERE (user_message_id IS NOT NULL);


--
-- Name: chat_messages_voice_assistant_reply_uidx; Type: INDEX; Schema: engine; Owner: -
--

CREATE UNIQUE INDEX chat_messages_voice_assistant_reply_uidx ON engine.chat_messages USING btree (user_message_id) WHERE ((role = 'assistant'::text) AND (channel = 'voice'::text));


--
-- Name: chat_session_members_member_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX chat_session_members_member_idx ON engine.chat_session_members USING btree (member_session_id);


--
-- Name: chat_turn_queue_active_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX chat_turn_queue_active_idx ON engine.chat_turn_queue USING btree (session_id, created_at DESC) WHERE (status = ANY (ARRAY['pending'::text, 'claimed'::text]));


--
-- Name: chat_turn_queue_merged_into_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX chat_turn_queue_merged_into_idx ON engine.chat_turn_queue USING btree (merged_into) WHERE (merged_into IS NOT NULL);


--
-- Name: companion_memories_extracted_owner_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX companion_memories_extracted_owner_idx ON engine.companion_memories USING btree (user_id, created_at DESC, id DESC) WHERE (category IS NOT NULL);


--
-- Name: companion_memories_profile_created_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX companion_memories_profile_created_idx ON engine.companion_memories USING btree (created_at, id) WHERE ((instance_id IS NULL) AND (category IS NOT NULL));


--
-- Name: idx_activities_event; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_activities_event ON engine.activities USING btree (event_id);


--
-- Name: idx_activities_session; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_activities_session ON engine.activities USING btree (session_id, created_at DESC);


--
-- Name: idx_affinity_events_affinity; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_affinity_events_affinity ON engine.companion_affinity_events USING btree (affinity_id);


--
-- Name: idx_affinity_events_affinity_created; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_affinity_events_affinity_created ON engine.companion_affinity_events USING btree (affinity_id, created_at DESC, id DESC);


--
-- Name: idx_affinity_events_user_message; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_affinity_events_user_message ON engine.companion_affinity_events USING btree (user_message_id) WHERE (user_message_id IS NOT NULL);


--
-- Name: idx_affinity_user; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_affinity_user ON engine.companion_affinity USING btree (user_id);


--
-- Name: idx_affinity_user_updated; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_affinity_user_updated ON engine.companion_affinity USING btree (user_id, updated_at DESC, session_id DESC);


--
-- Name: idx_chat_images_events_generation; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_images_events_generation ON engine.chat_images_events USING btree (generation_id);


--
-- Name: idx_chat_images_events_instance_time; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_images_events_instance_time ON engine.chat_images_events USING btree (instance_id, created_at DESC);


--
-- Name: idx_chat_images_events_session_time; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_images_events_session_time ON engine.chat_images_events USING btree (session_id, created_at DESC);


--
-- Name: idx_chat_images_events_user_time; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_images_events_user_time ON engine.chat_images_events USING btree (user_id, created_at DESC);


--
-- Name: idx_chat_messages_continues_from; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_messages_continues_from ON engine.chat_messages USING btree (continues_from_message_id) WHERE (continues_from_message_id IS NOT NULL);


--
-- Name: idx_chat_messages_generation; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_messages_generation ON engine.chat_messages USING btree (generation_id);


--
-- Name: idx_chat_messages_session; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_messages_session ON engine.chat_messages USING btree (session_id, sent_at DESC);


--
-- Name: idx_chat_messages_session_reacted_at; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_messages_session_reacted_at ON engine.chat_messages USING btree (session_id, reacted_at) WHERE (reaction IS NOT NULL);


--
-- Name: idx_chat_scene_events_generation; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_scene_events_generation ON engine.chat_scene_events USING btree (generation_id);


--
-- Name: idx_chat_scene_events_instance_time; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_scene_events_instance_time ON engine.chat_scene_events USING btree (instance_id, created_at DESC);


--
-- Name: idx_chat_scene_events_message; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_scene_events_message ON engine.chat_scene_events USING btree (message_id);


--
-- Name: idx_chat_scene_events_session; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_scene_events_session ON engine.chat_scene_events USING btree (session_id);


--
-- Name: idx_chat_sessions_instance; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_sessions_instance ON engine.chat_sessions USING btree (instance_id);


--
-- Name: idx_chat_sessions_user; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_sessions_user ON engine.chat_sessions USING btree (user_id);


--
-- Name: idx_chat_sessions_user_instance_channel; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_sessions_user_instance_channel ON engine.chat_sessions USING btree (user_id, instance_id, channel, last_active_at DESC);


--
-- Name: idx_chat_turn_queue_session_id; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_turn_queue_session_id ON engine.chat_turn_queue USING btree (session_id);


--
-- Name: idx_chat_video_events_generation; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_video_events_generation ON engine.chat_video_events USING btree (generation_id);


--
-- Name: idx_chat_video_events_message; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_video_events_message ON engine.chat_video_events USING btree (message_id);


--
-- Name: idx_chat_vision_events_generation; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_vision_events_generation ON engine.chat_vision_events USING btree (generation_id);


--
-- Name: idx_chat_vision_events_message; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_vision_events_message ON engine.chat_vision_events USING btree (message_id);


--
-- Name: idx_chat_vision_events_session; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_vision_events_session ON engine.chat_vision_events USING btree (session_id);


--
-- Name: idx_chat_vision_events_user_time; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_chat_vision_events_user_time ON engine.chat_vision_events USING btree (user_id, created_at DESC);


--
-- Name: idx_companion_affinity_events_generation; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_companion_affinity_events_generation ON engine.companion_affinity_events USING btree (generation_id);


--
-- Name: idx_companion_affinity_instance_id; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_companion_affinity_instance_id ON engine.companion_affinity USING btree (instance_id);


--
-- Name: idx_companion_decision_events_generation; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_companion_decision_events_generation ON engine.companion_decision_events USING btree (generation_id);


--
-- Name: idx_companion_decision_events_message; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_companion_decision_events_message ON engine.companion_decision_events USING btree (message_id);


--
-- Name: idx_companion_decision_events_run; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_companion_decision_events_run ON engine.companion_decision_events USING btree (run_id);


--
-- Name: idx_companion_decision_events_session; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_companion_decision_events_session ON engine.companion_decision_events USING btree (session_id);


--
-- Name: idx_companion_decision_events_user_time; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_companion_decision_events_user_time ON engine.companion_decision_events USING btree (user_id, created_at DESC);


--
-- Name: idx_companion_memories_instance_id; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_companion_memories_instance_id ON engine.companion_memories USING btree (instance_id);


--
-- Name: idx_companion_memories_session_id; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_companion_memories_session_id ON engine.companion_memories USING btree (session_id);


--
-- Name: idx_llm_generations_session; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_llm_generations_session ON engine.llm_generations USING btree (session_id);


--
-- Name: idx_llm_generations_task_created; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_llm_generations_task_created ON engine.llm_generations USING btree (task, created_at DESC);


--
-- Name: idx_memories_embedding; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_memories_embedding ON engine.companion_memories USING ivfflat (embedding vector_cosine_ops) WITH (lists='100');


--
-- Name: idx_memories_session; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_memories_session ON engine.companion_memories USING btree (session_id) WHERE (instance_id IS NOT NULL);


--
-- Name: idx_memories_user_profile; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_memories_user_profile ON engine.companion_memories USING btree (user_id) WHERE (instance_id IS NULL);


--
-- Name: idx_persona_friths_b; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_persona_friths_b ON engine.persona_friths USING btree (b_instance_id);


--
-- Name: idx_persona_instances_owner; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_persona_instances_owner ON engine.persona_instances USING btree (owner_uid);


--
-- Name: idx_persona_philia_events_pair; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_persona_philia_events_pair ON engine.persona_philia_events USING btree (a_instance_id, b_instance_id, created_at DESC);


--
-- Name: idx_persona_philias_b; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_persona_philias_b ON engine.persona_philias USING btree (b_instance_id);


--
-- Name: idx_persona_story_events_instance_time; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_persona_story_events_instance_time ON engine.persona_story_events USING btree (instance_id, created_at DESC);


--
-- Name: idx_persona_story_insights_owner; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_persona_story_insights_owner ON engine.persona_story_insights USING btree (owner_uid);


--
-- Name: idx_persona_story_memories_embedding; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_persona_story_memories_embedding ON engine.persona_story_memories USING ivfflat (embedding vector_cosine_ops) WITH (lists='100');


--
-- Name: idx_persona_story_memories_event_id; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_persona_story_memories_event_id ON engine.persona_story_memories USING btree (event_id);


--
-- Name: idx_persona_story_memories_instance; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_persona_story_memories_instance ON engine.persona_story_memories USING btree (owner_uid, instance_id);


--
-- Name: idx_persona_story_memories_instance_id; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_persona_story_memories_instance_id ON engine.persona_story_memories USING btree (instance_id);


--
-- Name: idx_relationship_episodes_first_message; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_relationship_episodes_first_message ON engine.relationship_episodes USING btree (first_message_id);


--
-- Name: idx_relationship_episodes_instance_ended; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_relationship_episodes_instance_ended ON engine.relationship_episodes USING btree (instance_id, ended_at DESC);


--
-- Name: idx_relationship_episodes_last_message; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_relationship_episodes_last_message ON engine.relationship_episodes USING btree (last_message_id);


--
-- Name: idx_relationship_journal_affinity_event; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_relationship_journal_affinity_event ON engine.relationship_journal USING btree (affinity_event_id);


--
-- Name: idx_relationship_journal_embedding; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_relationship_journal_embedding ON engine.relationship_journal USING ivfflat (embedding vector_cosine_ops) WITH (lists='100');


--
-- Name: idx_relationship_journal_instance_occurred; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_relationship_journal_instance_occurred ON engine.relationship_journal USING btree (instance_id, occurred_on);


--
-- Name: idx_relationship_journal_message; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_relationship_journal_message ON engine.relationship_journal USING btree (message_id);


--
-- Name: idx_relationship_journal_unembedded; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_relationship_journal_unembedded ON engine.relationship_journal USING btree (created_at) WHERE (embedding IS NULL);


--
-- Name: idx_relationship_scan_events_instance_created; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_relationship_scan_events_instance_created ON engine.relationship_scan_events USING btree (instance_id, created_at DESC);


--
-- Name: idx_row_deletions_export; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_row_deletions_export ON engine.row_deletions USING btree (deleted_at, id);


--
-- Name: idx_user_erasures_erased_at; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_user_erasures_erased_at ON engine.user_erasures USING btree (erased_at, user_id);


--
-- Name: idx_world_memories_embedding; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_world_memories_embedding ON engine.world_memories USING ivfflat (embedding vector_cosine_ops) WITH (lists='100');


--
-- Name: idx_world_memories_instance_id; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_world_memories_instance_id ON engine.world_memories USING btree (instance_id);


--
-- Name: idx_world_memories_owner_instance; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_world_memories_owner_instance ON engine.world_memories USING btree (owner_uid, instance_id);


--
-- Name: idx_world_post_comments_author_instance_id; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_world_post_comments_author_instance_id ON engine.world_post_comments USING btree (author_instance_id);


--
-- Name: idx_world_post_comments_thread; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_world_post_comments_thread ON engine.world_post_comments USING btree (post_id, created_at);


--
-- Name: idx_world_posts_due; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_world_posts_due ON engine.world_posts USING btree (owner_uid, scheduled_at) WHERE (published_at IS NULL);


--
-- Name: idx_world_posts_feed; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_world_posts_feed ON engine.world_posts USING btree (owner_uid, published_at DESC);


--
-- Name: idx_world_posts_instance_id; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_world_posts_instance_id ON engine.world_posts USING btree (instance_id);


--
-- Name: idx_world_posts_reply; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX idx_world_posts_reply ON engine.world_posts USING btree (last_user_comment_at) WHERE (last_user_comment_at IS NOT NULL);


--
-- Name: life_choices_event_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX life_choices_event_idx ON engine.life_choices USING btree (event_id);


--
-- Name: life_choices_message_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX life_choices_message_idx ON engine.life_choices USING btree (message_id);


--
-- Name: life_choices_session_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX life_choices_session_idx ON engine.life_choices USING btree (session_id, asked_at DESC);


--
-- Name: persona_events_cycle_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX persona_events_cycle_idx ON engine.persona_events USING btree (instance_id, kind, started_at DESC) WHERE (kind = ANY (ARRAY['period'::text, 'period_scare'::text]));


--
-- Name: persona_events_instance_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX persona_events_instance_idx ON engine.persona_events USING btree (instance_id, started_at DESC);


--
-- Name: persona_events_message_uidx; Type: INDEX; Schema: engine; Owner: -
--

CREATE UNIQUE INDEX persona_events_message_uidx ON engine.persona_events USING btree (message_id) WHERE (message_id IS NOT NULL);


--
-- Name: persona_events_session_key_uidx; Type: INDEX; Schema: engine; Owner: -
--

CREATE UNIQUE INDEX persona_events_session_key_uidx ON engine.persona_events USING btree (session_id, event_key);


--
-- Name: persona_instance_items_instance_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX persona_instance_items_instance_idx ON engine.persona_instance_items USING btree (instance_id, created_at);


--
-- Name: persona_instance_items_user_message_uidx; Type: INDEX; Schema: engine; Owner: -
--

CREATE UNIQUE INDEX persona_instance_items_user_message_uidx ON engine.persona_instance_items USING btree (user_message_id) WHERE (user_message_id IS NOT NULL);


--
-- Name: persona_instances_byoc_key_uniq; Type: INDEX; Schema: engine; Owner: -
--

CREATE UNIQUE INDEX persona_instances_byoc_key_uniq ON engine.persona_instances USING btree (byoc_key) WHERE (byoc_key IS NOT NULL);


--
-- Name: uq_relationship_journal_dedup; Type: INDEX; Schema: engine; Owner: -
--

CREATE UNIQUE INDEX uq_relationship_journal_dedup ON engine.relationship_journal USING btree (instance_id, dedup_key) WHERE (dedup_key IS NOT NULL);


--
-- Name: user_metadata_bio_changed_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX user_metadata_bio_changed_idx ON engine.user_metadata USING btree (bio_changed_at, user_id) WHERE (bio_changed_at IS NOT NULL);


--
-- Name: user_view_evidence_message_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX user_view_evidence_message_idx ON engine.user_view_evidence USING btree (message_id);


--
-- Name: user_views_updated_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX user_views_updated_idx ON engine.user_views USING btree (updated_at, id);


--
-- Name: user_views_user_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX user_views_user_idx ON engine.user_views USING btree (user_id);


--
-- Name: view_extraction_events_first_message_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX view_extraction_events_first_message_idx ON engine.view_extraction_events USING btree (first_message_id);


--
-- Name: view_extraction_events_generation_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX view_extraction_events_generation_idx ON engine.view_extraction_events USING btree (generation_id);


--
-- Name: view_extraction_events_last_message_idx; Type: INDEX; Schema: engine; Owner: -
--

CREATE INDEX view_extraction_events_last_message_idx ON engine.view_extraction_events USING btree (last_message_id);


--
-- Name: world_worldviews trg_world_worldviews_touch; Type: TRIGGER; Schema: engine; Owner: -
--

CREATE TRIGGER trg_world_worldviews_touch BEFORE UPDATE ON engine.world_worldviews FOR EACH ROW EXECUTE FUNCTION engine.touch_world_worldviews();


--
-- Name: activities activities_event_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.activities
    ADD CONSTRAINT activities_event_id_fkey FOREIGN KEY (event_id) REFERENCES engine.persona_events(id) ON DELETE SET NULL;


--
-- Name: activities activities_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.activities
    ADD CONSTRAINT activities_message_id_fkey FOREIGN KEY (message_id) REFERENCES engine.chat_messages(id) ON DELETE SET NULL;


--
-- Name: activities activities_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.activities
    ADD CONSTRAINT activities_session_id_fkey FOREIGN KEY (session_id) REFERENCES engine.chat_sessions(id) ON DELETE CASCADE;


--
-- Name: activities activities_sub_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.activities
    ADD CONSTRAINT activities_sub_session_id_fkey FOREIGN KEY (sub_session_id) REFERENCES engine.chat_sessions(id) ON DELETE CASCADE;


--
-- Name: chat_images_events chat_images_events_generation_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_images_events
    ADD CONSTRAINT chat_images_events_generation_id_fkey FOREIGN KEY (generation_id) REFERENCES engine.llm_generations(generation_id) ON DELETE SET NULL;


--
-- Name: chat_images_events chat_images_events_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_images_events
    ADD CONSTRAINT chat_images_events_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE SET NULL NOT VALID;


--
-- Name: chat_images_events chat_images_events_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_images_events
    ADD CONSTRAINT chat_images_events_session_id_fkey FOREIGN KEY (session_id) REFERENCES engine.chat_sessions(id) ON DELETE SET NULL NOT VALID;


--
-- Name: chat_message_reactions chat_message_reactions_member_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_message_reactions
    ADD CONSTRAINT chat_message_reactions_member_session_id_fkey FOREIGN KEY (member_session_id) REFERENCES engine.chat_sessions(id) ON DELETE SET NULL;


--
-- Name: chat_message_reactions chat_message_reactions_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_message_reactions
    ADD CONSTRAINT chat_message_reactions_message_id_fkey FOREIGN KEY (message_id) REFERENCES engine.chat_messages(id) ON DELETE CASCADE;


--
-- Name: chat_messages chat_messages_continues_from_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_messages
    ADD CONSTRAINT chat_messages_continues_from_message_id_fkey FOREIGN KEY (continues_from_message_id) REFERENCES engine.chat_messages(id) ON DELETE SET NULL NOT VALID;


--
-- Name: chat_messages chat_messages_generation_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_messages
    ADD CONSTRAINT chat_messages_generation_id_fkey FOREIGN KEY (generation_id) REFERENCES engine.llm_generations(generation_id) ON DELETE SET NULL;


--
-- Name: chat_messages chat_messages_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_messages
    ADD CONSTRAINT chat_messages_session_id_fkey FOREIGN KEY (session_id) REFERENCES engine.chat_sessions(id) ON DELETE CASCADE;


--
-- Name: chat_messages chat_messages_speaker_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_messages
    ADD CONSTRAINT chat_messages_speaker_session_id_fkey FOREIGN KEY (speaker_session_id) REFERENCES engine.chat_sessions(id) ON DELETE SET NULL;


--
-- Name: chat_messages chat_messages_user_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_messages
    ADD CONSTRAINT chat_messages_user_message_id_fkey FOREIGN KEY (user_message_id) REFERENCES engine.chat_messages(id) ON DELETE SET NULL NOT VALID;


--
-- Name: chat_scene_events chat_scene_events_generation_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_scene_events
    ADD CONSTRAINT chat_scene_events_generation_id_fkey FOREIGN KEY (generation_id) REFERENCES engine.llm_generations(generation_id) ON DELETE SET NULL;


--
-- Name: chat_scene_events chat_scene_events_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_scene_events
    ADD CONSTRAINT chat_scene_events_message_id_fkey FOREIGN KEY (message_id) REFERENCES engine.chat_messages(id) ON DELETE SET NULL;


--
-- Name: chat_scene_events chat_scene_events_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_scene_events
    ADD CONSTRAINT chat_scene_events_session_id_fkey FOREIGN KEY (session_id) REFERENCES engine.chat_sessions(id) ON DELETE SET NULL;


--
-- Name: chat_scene_state chat_scene_state_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_scene_state
    ADD CONSTRAINT chat_scene_state_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: chat_session_members chat_session_members_group_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_session_members
    ADD CONSTRAINT chat_session_members_group_session_id_fkey FOREIGN KEY (group_session_id) REFERENCES engine.chat_sessions(id) ON DELETE CASCADE;


--
-- Name: chat_session_members chat_session_members_member_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_session_members
    ADD CONSTRAINT chat_session_members_member_session_id_fkey FOREIGN KEY (member_session_id) REFERENCES engine.chat_sessions(id) ON DELETE CASCADE;


--
-- Name: chat_sessions chat_sessions_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_sessions
    ADD CONSTRAINT chat_sessions_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: chat_turn_queue chat_turn_queue_merged_into_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_turn_queue
    ADD CONSTRAINT chat_turn_queue_merged_into_fkey FOREIGN KEY (merged_into) REFERENCES engine.chat_turn_queue(id) ON DELETE SET NULL;


--
-- Name: chat_turn_queue chat_turn_queue_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_turn_queue
    ADD CONSTRAINT chat_turn_queue_session_id_fkey FOREIGN KEY (session_id) REFERENCES engine.chat_sessions(id) ON DELETE CASCADE;


--
-- Name: chat_turn_queue chat_turn_queue_user_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_turn_queue
    ADD CONSTRAINT chat_turn_queue_user_message_id_fkey FOREIGN KEY (user_message_id) REFERENCES engine.chat_messages(id) ON DELETE CASCADE;


--
-- Name: chat_video_events chat_video_events_generation_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_video_events
    ADD CONSTRAINT chat_video_events_generation_id_fkey FOREIGN KEY (generation_id) REFERENCES engine.llm_generations(generation_id) ON DELETE SET NULL;


--
-- Name: chat_video_events chat_video_events_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_video_events
    ADD CONSTRAINT chat_video_events_message_id_fkey FOREIGN KEY (message_id) REFERENCES engine.chat_messages(id) ON DELETE CASCADE;


--
-- Name: chat_vision_events chat_vision_events_generation_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_vision_events
    ADD CONSTRAINT chat_vision_events_generation_id_fkey FOREIGN KEY (generation_id) REFERENCES engine.llm_generations(generation_id) ON DELETE SET NULL;


--
-- Name: chat_vision_events chat_vision_events_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_vision_events
    ADD CONSTRAINT chat_vision_events_message_id_fkey FOREIGN KEY (message_id) REFERENCES engine.chat_messages(id) ON DELETE SET NULL NOT VALID;


--
-- Name: chat_vision_events chat_vision_events_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.chat_vision_events
    ADD CONSTRAINT chat_vision_events_session_id_fkey FOREIGN KEY (session_id) REFERENCES engine.chat_sessions(id) ON DELETE SET NULL NOT VALID;


--
-- Name: companion_affinity_events companion_affinity_events_affinity_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.companion_affinity_events
    ADD CONSTRAINT companion_affinity_events_affinity_id_fkey FOREIGN KEY (affinity_id) REFERENCES engine.companion_affinity(id) ON DELETE CASCADE;


--
-- Name: companion_affinity_events companion_affinity_events_generation_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.companion_affinity_events
    ADD CONSTRAINT companion_affinity_events_generation_id_fkey FOREIGN KEY (generation_id) REFERENCES engine.llm_generations(generation_id) ON DELETE SET NULL;


--
-- Name: companion_affinity_events companion_affinity_events_user_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.companion_affinity_events
    ADD CONSTRAINT companion_affinity_events_user_message_id_fkey FOREIGN KEY (user_message_id) REFERENCES engine.chat_messages(id) ON DELETE SET NULL;


--
-- Name: companion_affinity companion_affinity_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.companion_affinity
    ADD CONSTRAINT companion_affinity_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: companion_affinity companion_affinity_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.companion_affinity
    ADD CONSTRAINT companion_affinity_session_id_fkey FOREIGN KEY (session_id) REFERENCES engine.chat_sessions(id) ON DELETE CASCADE;


--
-- Name: companion_decision_events companion_decision_events_generation_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.companion_decision_events
    ADD CONSTRAINT companion_decision_events_generation_id_fkey FOREIGN KEY (generation_id) REFERENCES engine.llm_generations(generation_id) ON DELETE SET NULL;


--
-- Name: companion_decision_events companion_decision_events_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.companion_decision_events
    ADD CONSTRAINT companion_decision_events_message_id_fkey FOREIGN KEY (message_id) REFERENCES engine.chat_messages(id) ON DELETE SET NULL NOT VALID;


--
-- Name: companion_decision_events companion_decision_events_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.companion_decision_events
    ADD CONSTRAINT companion_decision_events_session_id_fkey FOREIGN KEY (session_id) REFERENCES engine.chat_sessions(id) ON DELETE SET NULL NOT VALID;


--
-- Name: companion_memories companion_memories_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.companion_memories
    ADD CONSTRAINT companion_memories_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: companion_memories companion_memories_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.companion_memories
    ADD CONSTRAINT companion_memories_session_id_fkey FOREIGN KEY (session_id) REFERENCES engine.chat_sessions(id) ON DELETE CASCADE;


--
-- Name: life_choices life_choices_event_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.life_choices
    ADD CONSTRAINT life_choices_event_id_fkey FOREIGN KEY (event_id) REFERENCES engine.persona_events(id) ON DELETE SET NULL;


--
-- Name: life_choices life_choices_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.life_choices
    ADD CONSTRAINT life_choices_message_id_fkey FOREIGN KEY (message_id) REFERENCES engine.chat_messages(id) ON DELETE SET NULL;


--
-- Name: life_choices life_choices_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.life_choices
    ADD CONSTRAINT life_choices_session_id_fkey FOREIGN KEY (session_id) REFERENCES engine.chat_sessions(id) ON DELETE CASCADE;


--
-- Name: llm_generations llm_generations_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.llm_generations
    ADD CONSTRAINT llm_generations_session_id_fkey FOREIGN KEY (session_id) REFERENCES engine.chat_sessions(id) ON DELETE SET NULL;


--
-- Name: persona_events persona_events_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_events
    ADD CONSTRAINT persona_events_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: persona_events persona_events_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_events
    ADD CONSTRAINT persona_events_message_id_fkey FOREIGN KEY (message_id) REFERENCES engine.chat_messages(id) ON DELETE SET NULL;


--
-- Name: persona_events persona_events_session_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_events
    ADD CONSTRAINT persona_events_session_id_fkey FOREIGN KEY (session_id) REFERENCES engine.chat_sessions(id) ON DELETE SET NULL;


--
-- Name: persona_friths persona_friths_a_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_friths
    ADD CONSTRAINT persona_friths_a_instance_id_fkey FOREIGN KEY (a_instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: persona_friths persona_friths_b_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_friths
    ADD CONSTRAINT persona_friths_b_instance_id_fkey FOREIGN KEY (b_instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: persona_instance_items persona_instance_items_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_instance_items
    ADD CONSTRAINT persona_instance_items_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: persona_instance_items persona_instance_items_user_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_instance_items
    ADD CONSTRAINT persona_instance_items_user_message_id_fkey FOREIGN KEY (user_message_id) REFERENCES engine.chat_messages(id) ON DELETE SET NULL;


--
-- Name: persona_instances persona_instances_genome_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_instances
    ADD CONSTRAINT persona_instances_genome_id_fkey FOREIGN KEY (genome_id) REFERENCES engine.persona_genomes(id) ON DELETE RESTRICT;


--
-- Name: persona_philia_events persona_philia_events_pair_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_philia_events
    ADD CONSTRAINT persona_philia_events_pair_fkey FOREIGN KEY (a_instance_id, b_instance_id) REFERENCES engine.persona_philias(a_instance_id, b_instance_id) ON DELETE CASCADE;


--
-- Name: persona_philias persona_philias_a_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_philias
    ADD CONSTRAINT persona_philias_a_instance_id_fkey FOREIGN KEY (a_instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: persona_philias persona_philias_b_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_philias
    ADD CONSTRAINT persona_philias_b_instance_id_fkey FOREIGN KEY (b_instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: persona_story_events persona_story_events_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_story_events
    ADD CONSTRAINT persona_story_events_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: persona_story_insights persona_story_insights_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_story_insights
    ADD CONSTRAINT persona_story_insights_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: persona_story_memories persona_story_memories_event_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_story_memories
    ADD CONSTRAINT persona_story_memories_event_id_fkey FOREIGN KEY (event_id) REFERENCES engine.persona_story_events(id) ON DELETE CASCADE;


--
-- Name: persona_story_memories persona_story_memories_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.persona_story_memories
    ADD CONSTRAINT persona_story_memories_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: relationship_arcs relationship_arcs_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.relationship_arcs
    ADD CONSTRAINT relationship_arcs_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: relationship_episodes relationship_episodes_first_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.relationship_episodes
    ADD CONSTRAINT relationship_episodes_first_message_id_fkey FOREIGN KEY (first_message_id) REFERENCES engine.chat_messages(id) ON DELETE SET NULL;


--
-- Name: relationship_episodes relationship_episodes_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.relationship_episodes
    ADD CONSTRAINT relationship_episodes_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: relationship_episodes relationship_episodes_last_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.relationship_episodes
    ADD CONSTRAINT relationship_episodes_last_message_id_fkey FOREIGN KEY (last_message_id) REFERENCES engine.chat_messages(id) ON DELETE SET NULL;


--
-- Name: relationship_journal relationship_journal_affinity_event_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.relationship_journal
    ADD CONSTRAINT relationship_journal_affinity_event_id_fkey FOREIGN KEY (affinity_event_id) REFERENCES engine.companion_affinity_events(id) ON DELETE SET NULL;


--
-- Name: relationship_journal relationship_journal_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.relationship_journal
    ADD CONSTRAINT relationship_journal_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: relationship_journal relationship_journal_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.relationship_journal
    ADD CONSTRAINT relationship_journal_message_id_fkey FOREIGN KEY (message_id) REFERENCES engine.chat_messages(id) ON DELETE SET NULL;


--
-- Name: relationship_scan_events relationship_scan_events_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.relationship_scan_events
    ADD CONSTRAINT relationship_scan_events_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE SET NULL;


--
-- Name: relationship_scan_state relationship_scan_state_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.relationship_scan_state
    ADD CONSTRAINT relationship_scan_state_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: user_view_evidence user_view_evidence_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.user_view_evidence
    ADD CONSTRAINT user_view_evidence_message_id_fkey FOREIGN KEY (message_id) REFERENCES engine.chat_messages(id) ON DELETE CASCADE;


--
-- Name: user_view_evidence user_view_evidence_view_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.user_view_evidence
    ADD CONSTRAINT user_view_evidence_view_id_fkey FOREIGN KEY (view_id) REFERENCES engine.user_views(id) ON DELETE CASCADE;


--
-- Name: view_extraction_events view_extraction_events_first_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.view_extraction_events
    ADD CONSTRAINT view_extraction_events_first_message_id_fkey FOREIGN KEY (first_message_id) REFERENCES engine.chat_messages(id) ON DELETE SET NULL;


--
-- Name: view_extraction_events view_extraction_events_generation_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.view_extraction_events
    ADD CONSTRAINT view_extraction_events_generation_id_fkey FOREIGN KEY (generation_id) REFERENCES engine.llm_generations(generation_id) ON DELETE SET NULL;


--
-- Name: view_extraction_events view_extraction_events_last_message_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.view_extraction_events
    ADD CONSTRAINT view_extraction_events_last_message_id_fkey FOREIGN KEY (last_message_id) REFERENCES engine.chat_messages(id) ON DELETE SET NULL;


--
-- Name: world_memories world_memories_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.world_memories
    ADD CONSTRAINT world_memories_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: world_post_comments world_post_comments_author_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.world_post_comments
    ADD CONSTRAINT world_post_comments_author_instance_id_fkey FOREIGN KEY (author_instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: world_post_comments world_post_comments_post_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.world_post_comments
    ADD CONSTRAINT world_post_comments_post_id_fkey FOREIGN KEY (post_id) REFERENCES engine.world_posts(id) ON DELETE CASCADE;


--
-- Name: world_posts world_posts_instance_id_fkey; Type: FK CONSTRAINT; Schema: engine; Owner: -
--

ALTER TABLE ONLY engine.world_posts
    ADD CONSTRAINT world_posts_instance_id_fkey FOREIGN KEY (instance_id) REFERENCES engine.persona_instances(id) ON DELETE CASCADE;


--
-- Name: activities; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.activities ENABLE ROW LEVEL SECURITY;

--
-- Name: chat_images_events; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.chat_images_events ENABLE ROW LEVEL SECURITY;

--
-- Name: chat_message_reactions; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.chat_message_reactions ENABLE ROW LEVEL SECURITY;

--
-- Name: chat_messages; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.chat_messages ENABLE ROW LEVEL SECURITY;

--
-- Name: chat_scene_events; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.chat_scene_events ENABLE ROW LEVEL SECURITY;

--
-- Name: chat_scene_state; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.chat_scene_state ENABLE ROW LEVEL SECURITY;

--
-- Name: chat_session_members; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.chat_session_members ENABLE ROW LEVEL SECURITY;

--
-- Name: chat_sessions; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.chat_sessions ENABLE ROW LEVEL SECURITY;

--
-- Name: chat_turn_queue; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.chat_turn_queue ENABLE ROW LEVEL SECURITY;

--
-- Name: chat_video_events; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.chat_video_events ENABLE ROW LEVEL SECURITY;

--
-- Name: chat_vision_events; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.chat_vision_events ENABLE ROW LEVEL SECURITY;

--
-- Name: companion_affinity; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.companion_affinity ENABLE ROW LEVEL SECURITY;

--
-- Name: companion_affinity_events; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.companion_affinity_events ENABLE ROW LEVEL SECURITY;

--
-- Name: companion_decision_events; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.companion_decision_events ENABLE ROW LEVEL SECURITY;

--
-- Name: companion_memories; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.companion_memories ENABLE ROW LEVEL SECURITY;

--
-- Name: error_handling_config; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.error_handling_config ENABLE ROW LEVEL SECURITY;

--
-- Name: life_choices; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.life_choices ENABLE ROW LEVEL SECURITY;

--
-- Name: llm_generations; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.llm_generations ENABLE ROW LEVEL SECURITY;

--
-- Name: persona_events; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.persona_events ENABLE ROW LEVEL SECURITY;

--
-- Name: persona_friths; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.persona_friths ENABLE ROW LEVEL SECURITY;

--
-- Name: persona_genomes; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.persona_genomes ENABLE ROW LEVEL SECURITY;

--
-- Name: persona_instance_items; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.persona_instance_items ENABLE ROW LEVEL SECURITY;

--
-- Name: persona_instances; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.persona_instances ENABLE ROW LEVEL SECURITY;

--
-- Name: persona_philia_events; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.persona_philia_events ENABLE ROW LEVEL SECURITY;

--
-- Name: persona_philias; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.persona_philias ENABLE ROW LEVEL SECURITY;

--
-- Name: persona_story_events; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.persona_story_events ENABLE ROW LEVEL SECURITY;

--
-- Name: persona_story_insights; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.persona_story_insights ENABLE ROW LEVEL SECURITY;

--
-- Name: persona_story_memories; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.persona_story_memories ENABLE ROW LEVEL SECURITY;

--
-- Name: relationship_arcs; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.relationship_arcs ENABLE ROW LEVEL SECURITY;

--
-- Name: relationship_episodes; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.relationship_episodes ENABLE ROW LEVEL SECURITY;

--
-- Name: relationship_journal; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.relationship_journal ENABLE ROW LEVEL SECURITY;

--
-- Name: relationship_scan_events; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.relationship_scan_events ENABLE ROW LEVEL SECURITY;

--
-- Name: relationship_scan_state; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.relationship_scan_state ENABLE ROW LEVEL SECURITY;

--
-- Name: row_deletions; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.row_deletions ENABLE ROW LEVEL SECURITY;

--
-- Name: user_erasures; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.user_erasures ENABLE ROW LEVEL SECURITY;

--
-- Name: user_metadata; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.user_metadata ENABLE ROW LEVEL SECURITY;

--
-- Name: user_view_evidence; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.user_view_evidence ENABLE ROW LEVEL SECURITY;

--
-- Name: user_views; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.user_views ENABLE ROW LEVEL SECURITY;

--
-- Name: view_extraction_events; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.view_extraction_events ENABLE ROW LEVEL SECURITY;

--
-- Name: world_enrollments; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.world_enrollments ENABLE ROW LEVEL SECURITY;

--
-- Name: world_memories; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.world_memories ENABLE ROW LEVEL SECURITY;

--
-- Name: world_post_comments; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.world_post_comments ENABLE ROW LEVEL SECURITY;

--
-- Name: world_posts; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.world_posts ENABLE ROW LEVEL SECURITY;

--
-- Name: world_states; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.world_states ENABLE ROW LEVEL SECURITY;

--
-- Name: world_worldviews; Type: ROW SECURITY; Schema: engine; Owner: -
--

ALTER TABLE engine.world_worldviews ENABLE ROW LEVEL SECURITY;

--
-- PostgreSQL database dump complete
--


--
-- Supabase lockdown, carried from the folded chain: REVOKE the PostgREST
-- roles where they exist, on every table of the schema, and hide the schema
-- from them. RLS enables are table properties and appear above.
--

DO $baseline_lockdown$
DECLARE t regclass;
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'anon') THEN
        FOR t IN SELECT c.oid::regclass FROM pg_class c
                   JOIN pg_namespace n ON n.oid = c.relnamespace
                  WHERE n.nspname = 'engine' AND c.relkind = 'r' LOOP
            EXECUTE format('REVOKE ALL ON %s FROM anon', t);
        END LOOP;
        REVOKE USAGE ON SCHEMA engine FROM anon;
        REVOKE ALL ON public._sqlx_migrations FROM anon;
    END IF;
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'authenticated') THEN
        FOR t IN SELECT c.oid::regclass FROM pg_class c
                   JOIN pg_namespace n ON n.oid = c.relnamespace
                  WHERE n.nspname = 'engine' AND c.relkind = 'r' LOOP
            EXECUTE format('REVOKE ALL ON %s FROM authenticated', t);
        END LOOP;
        REVOKE USAGE ON SCHEMA engine FROM authenticated;
        REVOKE ALL ON public._sqlx_migrations FROM authenticated;
    END IF;
END
$baseline_lockdown$;

-- public._sqlx_migrations exists before any migration runs (sqlx creates
-- it); the folded chain locked it down, and RLS on it is carried here.
ALTER TABLE public._sqlx_migrations ENABLE ROW LEVEL SECURITY;

--
-- The one constant seed in the folded chain: the chat-stream failure
-- fallback phrases. Everything else data-touching in it was a no-op on an
-- empty database.
--
INSERT INTO engine.error_handling_config (kind, payload) VALUES
  ('chat_stream_failure_fallback_phrases',
   '["huh?","hm?","...","oh?","mhm","ok","👀","😅","say again?","wait what?"]'::jsonb);
