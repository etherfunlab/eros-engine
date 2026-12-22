-- SPDX-License-Identifier: AGPL-3.0-only
--
-- What two of a user's personas are to each other. One row per pair, the
-- smaller instance id first; both sides belong to one owner, which the writes
-- enforce.

-- The given bond: a fixed text the caller writes.
CREATE TABLE engine.persona_friths (
    a_instance_id uuid NOT NULL REFERENCES engine.persona_instances (id) ON DELETE CASCADE,
    b_instance_id uuid NOT NULL REFERENCES engine.persona_instances (id) ON DELETE CASCADE,
    content       text NOT NULL,
    kin           boolean NOT NULL DEFAULT false,
    -- Kept when the text is replaced.
    created_at    timestamptz NOT NULL DEFAULT now(),
    updated_at    timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (a_instance_id, b_instance_id),
    CONSTRAINT persona_friths_ordered CHECK (a_instance_id < b_instance_id),
    CONSTRAINT persona_friths_content_length CHECK (char_length(content) BETWEEN 1 AND 200)
);
CREATE INDEX idx_persona_friths_b ON engine.persona_friths (b_instance_id);
ALTER TABLE engine.persona_friths ENABLE ROW LEVEL SECURITY;

-- The grown bond: a's feeling for b (ab), b's for a (ba), and one status and
-- one cold war for the pair. Tiers and labels are computed, never stored.
CREATE TABLE engine.persona_philias (
    a_instance_id  uuid NOT NULL REFERENCES engine.persona_instances (id) ON DELETE CASCADE,
    b_instance_id  uuid NOT NULL REFERENCES engine.persona_instances (id) ON DELETE CASCADE,
    ab_trust       double precision NOT NULL DEFAULT 0,
    ab_intrigue    double precision NOT NULL DEFAULT 0,
    ab_intimacy    double precision NOT NULL DEFAULT 0,
    ab_tension     double precision NOT NULL DEFAULT 0,
    ba_trust       double precision NOT NULL DEFAULT 0,
    ba_intrigue    double precision NOT NULL DEFAULT 0,
    ba_intimacy    double precision NOT NULL DEFAULT 0,
    ba_tension     double precision NOT NULL DEFAULT 0,
    status         text NOT NULL DEFAULT 'none',
    cold_war_since timestamptz,
    created_at     timestamptz NOT NULL DEFAULT now(),
    updated_at     timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (a_instance_id, b_instance_id),
    CONSTRAINT persona_philias_ordered CHECK (a_instance_id < b_instance_id)
);
CREATE INDEX idx_persona_philias_b ON engine.persona_philias (b_instance_id);
ALTER TABLE engine.persona_philias ENABLE ROW LEVEL SECURITY;

-- One row per settled meeting; every movement can be replayed from it.
CREATE TABLE engine.persona_philia_events (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    a_instance_id uuid NOT NULL,
    b_instance_id uuid NOT NULL,
    -- What happened; NULL on a row that only seated the pair.
    content       text,
    -- The accepted entry: start, grades, patience, ask.
    verdict       jsonb NOT NULL,
    -- NULL when this event created the pair's row.
    state_before  jsonb,
    state_after   jsonb NOT NULL,
    generation_id text,
    created_at    timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT persona_philia_events_pair_fkey
        FOREIGN KEY (a_instance_id, b_instance_id)
        REFERENCES engine.persona_philias (a_instance_id, b_instance_id) ON DELETE CASCADE
);
CREATE INDEX idx_persona_philia_events_pair
    ON engine.persona_philia_events (a_instance_id, b_instance_id, created_at DESC);
ALTER TABLE engine.persona_philia_events ENABLE ROW LEVEL SECURITY;

-- Supabase lockdown, as on every table of the schema.
DO $lockdown$
DECLARE r text;
BEGIN
    FOREACH r IN ARRAY ARRAY['anon', 'authenticated'] LOOP
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = r) THEN
            EXECUTE format('REVOKE ALL ON engine.persona_friths, engine.persona_philias, '
                           'engine.persona_philia_events FROM %I', r);
        END IF;
    END LOOP;
END
$lockdown$;
