CREATE TABLE source_revisions (
    id UUID PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES sources(id),
    config JSONB NOT NULL,
    config_sha256 TEXT NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(source_id, config_sha256)
);
INSERT INTO source_revisions(id, source_id, config, config_sha256)
SELECT gen_random_uuid(), source_id, config, encode(sha256(convert_to(config::text, 'UTF8')), 'hex')
FROM (SELECT id AS source_id, config FROM sources UNION SELECT source_id, source_snapshot FROM ingestion_runs) s;
ALTER TABLE sources ADD COLUMN revision_id UUID REFERENCES source_revisions(id);
UPDATE sources s SET revision_id=r.id FROM source_revisions r WHERE r.source_id=s.id AND r.config=s.config;
ALTER TABLE ingestion_runs ADD COLUMN source_revision_id UUID REFERENCES source_revisions(id);
UPDATE ingestion_runs i SET source_revision_id=r.id FROM source_revisions r WHERE r.source_id=i.source_id AND r.config=i.source_snapshot;
ALTER TABLE ingestion_runs ALTER COLUMN source_revision_id SET NOT NULL;
ALTER TABLE ingestion_runs ADD COLUMN trigger TEXT NOT NULL DEFAULT 'manual' CHECK (trigger IN ('manual','scheduled'));
ALTER TABLE fetches ADD COLUMN reserved_at TIMESTAMPTZ;
ALTER TABLE fetches ADD COLUMN remote_addr TEXT;

CREATE TABLE source_state (
    source_id TEXT PRIMARY KEY REFERENCES sources(id),
    enabled BOOLEAN NOT NULL,
    interval_secs BIGINT CHECK (interval_secs > 0),
    next_due_at TIMESTAMPTZ,
    retry_attempt INTEGER NOT NULL DEFAULT 0 CHECK (retry_attempt >= 0),
    failure_streak INTEGER NOT NULL DEFAULT 0 CHECK (failure_streak >= 0),
    active_run_id UUID UNIQUE REFERENCES ingestion_runs(id),
    lease_until TIMESTAMPTZ,
    CHECK ((active_run_id IS NULL) = (lease_until IS NULL))
);
INSERT INTO source_state(source_id, enabled)
SELECT id, COALESCE((config->>'enabled')::boolean, false) FROM sources;
CREATE INDEX source_state_due_idx ON source_state(next_due_at) WHERE enabled;

CREATE TABLE origin_budgets (
    origin TEXT PRIMARY KEY,
    min_interval_ms BIGINT NOT NULL CHECK (min_interval_ms >= 0),
    next_allowed_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    cooldown_until TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    last_activity_at TIMESTAMPTZ NOT NULL DEFAULT '-infinity',
    blocked BOOLEAN NOT NULL DEFAULT false,
    active_fetch_id UUID REFERENCES fetches(id),
    reservation_until TIMESTAMPTZ,
    CHECK ((active_fetch_id IS NULL) = (reservation_until IS NULL))
);
