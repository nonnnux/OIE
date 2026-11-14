CREATE TABLE discovery_scopes (
 id TEXT PRIMARY KEY, policy JSONB NOT NULL, request_count INTEGER NOT NULL DEFAULT 0,
 job_count INTEGER NOT NULL DEFAULT 0, state TEXT NOT NULL DEFAULT 'active' CHECK(state IN ('active','paused')),
 expires_at TIMESTAMPTZ NOT NULL, actor TEXT NOT NULL DEFAULT current_user, recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE discovery_jobs (
 id UUID PRIMARY KEY, scope_id TEXT NOT NULL REFERENCES discovery_scopes(id), canonical_url TEXT NOT NULL,
 depth INTEGER NOT NULL CHECK(depth BETWEEN 0 AND 8), priority INTEGER NOT NULL DEFAULT 0,
 parent_request UUID, reason TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'queued' CHECK(state IN ('queued','leased','succeeded','failed','blocked')),
 attempts INTEGER NOT NULL DEFAULT 0, not_before TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 lease_token UUID, lease_until TIMESTAMPTZ, error_code TEXT,
 recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(), finished_at TIMESTAMPTZ,
 UNIQUE(scope_id,canonical_url), CHECK((lease_token IS NULL)=(lease_until IS NULL))
);
CREATE INDEX discovery_jobs_due_idx ON discovery_jobs(priority DESC,not_before) WHERE state='queued';
CREATE TABLE discovery_requests (
 id UUID PRIMARY KEY, job_id UUID NOT NULL REFERENCES discovery_jobs(id), lease_token UUID NOT NULL,
 requested_url TEXT NOT NULL,purpose TEXT NOT NULL CHECK(purpose IN ('robots','content')),
 reserved_until TIMESTAMPTZ NOT NULL, reserved_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 requested_at TIMESTAMPTZ,received_at TIMESTAMPTZ,status INTEGER,response_headers JSONB NOT NULL DEFAULT '{}',
 body BYTEA NOT NULL DEFAULT '',body_sha256 TEXT NOT NULL,body_complete BOOLEAN NOT NULL DEFAULT false,
 error_code TEXT NOT NULL DEFAULT 'response_unobserved',remote_addr TEXT,
 CHECK(status IS NULL OR status BETWEEN 100 AND 599)
);
ALTER TABLE discovery_jobs ADD CONSTRAINT discovery_job_parent_request_fk FOREIGN KEY(parent_request) REFERENCES discovery_requests(id);
CREATE TABLE discovery_candidates (
 id TEXT PRIMARY KEY,canonical_url TEXT NOT NULL UNIQUE,recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE discovery_observations (
 id TEXT PRIMARY KEY,candidate_id TEXT NOT NULL REFERENCES discovery_candidates(id),
 request_id UUID NOT NULL REFERENCES discovery_requests(id),relationship TEXT NOT NULL,metadata JSONB NOT NULL,
 recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),UNIQUE(candidate_id,request_id,relationship)
);
CREATE INDEX discovery_candidate_observations_idx ON discovery_observations(candidate_id,recorded_at);
CREATE TABLE discovery_reviews (
 id TEXT PRIMARY KEY,candidate_id TEXT NOT NULL REFERENCES discovery_candidates(id),
 decision TEXT NOT NULL CHECK(decision IN ('requires_review','rejected','collection_approved')),
 license TEXT NOT NULL,access_basis TEXT NOT NULL,reviewed_at TIMESTAMPTZ NOT NULL,
 supersedes TEXT UNIQUE REFERENCES discovery_reviews(id),actor TEXT NOT NULL DEFAULT current_user,
 recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE discovery_exports (
 id TEXT PRIMARY KEY,review_id TEXT NOT NULL REFERENCES discovery_reviews(id),source_id TEXT NOT NULL,
 disabled_registry JSONB NOT NULL,config_sha256 TEXT NOT NULL,recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE discovery_characterizations (
 id TEXT PRIMARY KEY,candidate_id TEXT NOT NULL REFERENCES discovery_candidates(id),observation_id TEXT NOT NULL REFERENCES discovery_observations(id),
 method TEXT NOT NULL,version TEXT NOT NULL,config_sha256 TEXT NOT NULL,output JSONB,error_code TEXT,
 recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),CHECK((output IS NULL)<>(error_code IS NULL))
);
