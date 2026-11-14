-- Additive semantic authority. Widen the outbox kind atomically; preserve every old row.
ALTER TABLE graph_outbox DROP CONSTRAINT graph_outbox_kind_check,
 ADD CONSTRAINT graph_outbox_kind_check CHECK(kind IN ('revision','observation','evidence','claim','semantic'));
-- Confirmation is recorded by a later transaction, after authoritative rows commit.
CREATE TABLE semantic_publications (
 id TEXT PRIMARY KEY,kind TEXT NOT NULL,confirmed_at TIMESTAMPTZ
);
CREATE FUNCTION oie_semantic_visible(key TEXT,cutoff TIMESTAMPTZ) RETURNS BOOLEAN LANGUAGE SQL STABLE AS $$
 SELECT EXISTS(SELECT 1 FROM semantic_publications WHERE id=key AND confirmed_at IS NOT NULL AND (cutoff IS NULL OR confirmed_at<=cutoff))
$$;
CREATE FUNCTION oie_semantic_known_at(key TEXT) RETURNS TIMESTAMPTZ LANGUAGE SQL STABLE AS $$
 SELECT confirmed_at FROM semantic_publications WHERE id=key
$$;
CREATE TABLE semantic_runs (
 id TEXT PRIMARY KEY,
 evidence_id UUID NOT NULL REFERENCES document_evidence(id),
 document_id UUID NOT NULL REFERENCES documents(id),
 input_sha256 TEXT NOT NULL,
 config_sha256 TEXT NOT NULL,
 extractor_id TEXT NOT NULL,
 extractor_version TEXT NOT NULL,
 schema_version INTEGER NOT NULL CHECK(schema_version=1),
 config JSONB NOT NULL,
 output JSONB NOT NULL,
 output_sha256 TEXT NOT NULL,
 supersedes TEXT REFERENCES semantic_runs(id),
 revision_reason TEXT NOT NULL CHECK(revision_reason IN ('initial','extractor_revision','source_correction')),
 recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 available_at TIMESTAMPTZ NOT NULL,
 CHECK((supersedes IS NULL)=(revision_reason='initial'))
);
CREATE INDEX semantic_runs_document_idx ON semantic_runs(document_id,available_at);
CREATE INDEX semantic_runs_evidence_idx ON semantic_runs(evidence_id,available_at);
CREATE TABLE semantic_objects (
 id TEXT PRIMARY KEY,
 run_id TEXT NOT NULL REFERENCES semantic_runs(id),
 local_id TEXT NOT NULL,
 kind TEXT NOT NULL CHECK(kind IN ('mention','candidate','claim')),
 parent_id TEXT REFERENCES semantic_objects(id),
 subject_id TEXT REFERENCES semantic_objects(id),
 object_id TEXT REFERENCES semantic_objects(id),
 payload JSONB NOT NULL,
 payload_sha256 TEXT NOT NULL,
 UNIQUE(run_id,local_id)
);
CREATE INDEX semantic_objects_run_kind_idx ON semantic_objects(run_id,kind);
CREATE INDEX semantic_claim_signature_idx ON semantic_objects((payload->>'subject_key'),(payload->>'predicate')) WHERE kind='claim';
CREATE TABLE semantic_reviews (
 id TEXT PRIMARY KEY,run_id TEXT NOT NULL REFERENCES semantic_runs(id),
 decision TEXT NOT NULL CHECK(decision IN ('approved','rejected')),
 supersedes TEXT UNIQUE REFERENCES semantic_reviews(id),
 basis TEXT NOT NULL,actor TEXT NOT NULL DEFAULT current_user,
 recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX semantic_reviews_run_idx ON semantic_reviews(run_id,recorded_at);
CREATE TABLE semantic_resolutions (
 id TEXT PRIMARY KEY,mention_id TEXT NOT NULL REFERENCES semantic_objects(id),
 candidate_id TEXT REFERENCES semantic_objects(id),entity_id TEXT REFERENCES knowledge_entities(id),
 decision TEXT NOT NULL CHECK(decision IN ('resolved','candidate','ambiguous','rejected','requires_review')),
 supersedes TEXT UNIQUE REFERENCES semantic_resolutions(id),
 basis TEXT NOT NULL,actor TEXT NOT NULL DEFAULT current_user,
 recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 CHECK((decision='resolved')=(entity_id IS NOT NULL))
);
CREATE INDEX semantic_resolutions_mention_idx ON semantic_resolutions(mention_id,recorded_at);
CREATE TABLE semantic_entity_origins (
 entity_id TEXT PRIMARY KEY REFERENCES knowledge_entities(id),
 review_id TEXT NOT NULL REFERENCES semantic_publications(id)
);
CREATE TABLE semantic_identity_reviews (
 id TEXT PRIMARY KEY,left_entity TEXT NOT NULL REFERENCES knowledge_entities(id),right_entity TEXT NOT NULL REFERENCES knowledge_entities(id),
 action TEXT NOT NULL CHECK(action IN ('merge','undo')),
 supersedes TEXT UNIQUE REFERENCES semantic_identity_reviews(id),
 evidence_ids JSONB NOT NULL,basis TEXT NOT NULL,actor TEXT NOT NULL DEFAULT current_user,
 recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),CHECK(left_entity<right_entity)
);
CREATE INDEX semantic_identity_pair_idx ON semantic_identity_reviews(left_entity,right_entity,recorded_at);
CREATE TABLE semantic_lineage_reviews (
 id TEXT PRIMARY KEY,evidence_id UUID NOT NULL REFERENCES document_evidence(id),
 other_evidence_id UUID NOT NULL REFERENCES document_evidence(id),
 relation TEXT NOT NULL CHECK(relation IN ('copy_of','independent','retracted')),
 supersedes TEXT UNIQUE REFERENCES semantic_lineage_reviews(id),
 basis TEXT NOT NULL,actor TEXT NOT NULL DEFAULT current_user,
 recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),CHECK(evidence_id<>other_evidence_id)
);
CREATE INDEX semantic_lineage_evidence_idx ON semantic_lineage_reviews(evidence_id,recorded_at);
CREATE TABLE semantic_correlations (
 id TEXT PRIMARY KEY,left_claim TEXT NOT NULL REFERENCES semantic_objects(id),right_claim TEXT NOT NULL REFERENCES semantic_objects(id),
 kind TEXT NOT NULL CHECK(kind IN ('equivalent','related','contradiction_candidate','more_specific','more_general','superseded','corroboration_candidate','repetition')),
 method TEXT NOT NULL,version TEXT NOT NULL,
 payload JSONB NOT NULL,recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),CHECK(left_claim<>right_claim)
);
CREATE INDEX semantic_correlation_claim_idx ON semantic_correlations(left_claim,right_claim,recorded_at);
CREATE TABLE semantic_correlation_reviews (
 id TEXT PRIMARY KEY,correlation_id TEXT NOT NULL REFERENCES semantic_correlations(id),
 decision TEXT NOT NULL CHECK(decision IN ('approved','rejected')),
 supersedes TEXT UNIQUE REFERENCES semantic_correlation_reviews(id),
 basis TEXT NOT NULL,actor TEXT NOT NULL DEFAULT current_user,
 recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE semantic_verifications (
 id TEXT PRIMARY KEY,claim_id TEXT NOT NULL REFERENCES semantic_objects(id),
 state TEXT NOT NULL CHECK(state IN ('uncertain','disputed','independently_verified')),
 procedure TEXT NOT NULL,correlation_id TEXT REFERENCES semantic_correlations(id),evidence_ids JSONB NOT NULL,
 supersedes TEXT UNIQUE REFERENCES semantic_verifications(id),
 basis TEXT NOT NULL,actor TEXT NOT NULL DEFAULT current_user,
 recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX semantic_verifications_claim_idx ON semantic_verifications(claim_id,recorded_at);
