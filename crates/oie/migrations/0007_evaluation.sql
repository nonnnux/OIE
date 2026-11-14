CREATE TABLE evaluation_corpora (
 id TEXT PRIMARY KEY, label TEXT NOT NULL, protocol JSONB NOT NULL,
 model_sha256 TEXT NOT NULL CHECK(length(model_sha256)=64), config_sha256 TEXT NOT NULL CHECK(length(config_sha256)=64),
 origin TEXT NOT NULL CHECK(origin IN ('preserved_public','synthetic_workflow_test')),
 recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE evaluation_samples (
 id TEXT PRIMARY KEY, corpus_id TEXT NOT NULL REFERENCES evaluation_corpora(id),
 evidence_id UUID NOT NULL REFERENCES document_evidence(id), document_id UUID NOT NULL REFERENCES documents(id),
 source_id TEXT NOT NULL REFERENCES sources(id), content_sha256 TEXT NOT NULL, body_sha256 TEXT NOT NULL,
 partition TEXT NOT NULL CHECK(partition IN ('development','heldout')), strata JSONB NOT NULL,
 recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 UNIQUE(corpus_id,body_sha256)
);
CREATE TABLE evaluation_predictions (
 id TEXT PRIMARY KEY, sample_id TEXT NOT NULL REFERENCES evaluation_samples(id),
 method TEXT NOT NULL, version TEXT NOT NULL, ablation TEXT NOT NULL, config_sha256 TEXT NOT NULL,
 output JSONB, error_code TEXT, recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 CHECK((output IS NULL)<>(error_code IS NULL)), UNIQUE(sample_id,method,version,ablation,config_sha256)
);
CREATE TABLE evaluation_reviewers (
 id TEXT PRIMARY KEY, kind TEXT NOT NULL CHECK(kind IN ('assistant','model','human_claimed')),
 independent_of_implementation BOOLEAN NOT NULL, attestation_reference TEXT NOT NULL,
 actor TEXT NOT NULL DEFAULT current_user, recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE evaluation_annotations (
 id TEXT PRIMARY KEY, sample_id TEXT NOT NULL REFERENCES evaluation_samples(id), reviewer_id TEXT NOT NULL REFERENCES evaluation_reviewers(id),
 labels JSONB NOT NULL, labels_sha256 TEXT NOT NULL, supersedes TEXT UNIQUE REFERENCES evaluation_annotations(id),
 actor TEXT NOT NULL DEFAULT current_user, recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX evaluation_annotation_sample_idx ON evaluation_annotations(sample_id,reviewer_id,recorded_at);
CREATE TABLE evaluation_adjudications (
 id TEXT PRIMARY KEY, sample_id TEXT NOT NULL REFERENCES evaluation_samples(id),
 left_annotation TEXT NOT NULL REFERENCES evaluation_annotations(id), right_annotation TEXT NOT NULL REFERENCES evaluation_annotations(id),
 adjudicator TEXT NOT NULL REFERENCES evaluation_reviewers(id), selected_labels JSONB NOT NULL,
 basis TEXT NOT NULL, external_human_attestation TEXT NOT NULL,
 supersedes TEXT UNIQUE REFERENCES evaluation_adjudications(id),
 actor TEXT NOT NULL DEFAULT current_user, recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 CHECK(left_annotation<>right_annotation)
);
