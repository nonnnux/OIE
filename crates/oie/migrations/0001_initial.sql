CREATE TABLE sources (
    id TEXT PRIMARY KEY,
    config JSONB NOT NULL,
    registered_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);

CREATE TABLE ingestion_runs (
    id UUID PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES sources(id),
    source_snapshot JSONB NOT NULL,
    started_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    finished_at TIMESTAMPTZ,
    state TEXT NOT NULL DEFAULT 'running' CHECK (state IN ('running', 'succeeded', 'failed')),
    error_code TEXT,
    documents_seen INTEGER CHECK (documents_seen >= 0),
    documents_inserted INTEGER CHECK (documents_inserted >= 0),
    CHECK ((state = 'running') = (finished_at IS NULL)),
    CHECK (state <> 'failed' OR error_code IS NOT NULL)
);

CREATE TABLE fetches (
    id UUID PRIMARY KEY,
    run_id UUID NOT NULL REFERENCES ingestion_runs(id),
    purpose TEXT NOT NULL CHECK (purpose IN ('robots', 'content')),
    requested_url TEXT NOT NULL,
    requested_at TIMESTAMPTZ NOT NULL,
    received_at TIMESTAMPTZ NOT NULL,
    status INTEGER CHECK (status BETWEEN 100 AND 599),
    response_headers JSONB NOT NULL,
    body BYTEA NOT NULL,
    body_sha256 TEXT NOT NULL CHECK (body_sha256 ~ '^[0-9a-f]{64}$'),
    body_complete BOOLEAN NOT NULL,
    error_code TEXT,
    CHECK (status IS NOT NULL OR (NOT body_complete AND error_code IS NOT NULL))
);

CREATE TABLE documents (
    id UUID PRIMARY KEY,
    content_sha256 TEXT NOT NULL UNIQUE CHECK (content_sha256 ~ '^[0-9a-f]{64}$'),
    normalization_version SMALLINT NOT NULL CHECK (normalization_version = 1),
    title TEXT NOT NULL,
    body TEXT NOT NULL,
    epistemic_status TEXT NOT NULL DEFAULT 'reported_claim' CHECK (epistemic_status = 'reported_claim'),
    first_ingested_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CHECK (title <> '' OR body <> '')
);

CREATE TABLE document_evidence (
    id UUID PRIMARY KEY,
    document_id UUID NOT NULL REFERENCES documents(id),
    fetch_id UUID NOT NULL REFERENCES fetches(id),
    item_locator TEXT NOT NULL,
    source_item_key TEXT,
    reported_url TEXT,
    reported_published_at TIMESTAMPTZ,
    reported_modified_at TIMESTAMPTZ,
    observed_at TIMESTAMPTZ NOT NULL,
    UNIQUE (fetch_id, item_locator)
);

CREATE INDEX ingestion_runs_source_idx ON ingestion_runs(source_id, started_at DESC);
CREATE INDEX fetches_run_idx ON fetches(run_id);
CREATE INDEX document_evidence_document_idx ON document_evidence(document_id, observed_at DESC);
CREATE INDEX document_evidence_fetch_idx ON document_evidence(fetch_id);
