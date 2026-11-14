CREATE TABLE knowledge_entities (
    id TEXT PRIMARY KEY,
    namespace TEXT NOT NULL,
    external_id TEXT NOT NULL,
    category TEXT NOT NULL,
    canonical_name TEXT NOT NULL,
    evidence_id UUID NOT NULL REFERENCES document_evidence(id),
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(namespace,external_id)
);
CREATE TABLE knowledge_mentions (
    id TEXT PRIMARY KEY,
    evidence_id UUID NOT NULL REFERENCES document_evidence(id),
    original_text TEXT NOT NULL,
    category TEXT NOT NULL,
    language TEXT,
    entity_id TEXT REFERENCES knowledge_entities(id),
    candidate_ids JSONB NOT NULL DEFAULT '[]',
    resolution_state TEXT NOT NULL CHECK(resolution_state IN ('unresolved','ambiguous','identifier_assertion')),
    method TEXT NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX knowledge_mentions_entity_idx ON knowledge_mentions(entity_id,recorded_at);
CREATE TABLE knowledge_claims (
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES sources(id),
    external_key TEXT NOT NULL,
    revision_key TEXT NOT NULL,
    subject_id TEXT NOT NULL REFERENCES knowledge_mentions(id),
    predicate TEXT NOT NULL,
    object_id TEXT NOT NULL REFERENCES knowledge_mentions(id),
    polarity BOOLEAN NOT NULL,
    assertion_type TEXT NOT NULL CHECK(assertion_type IN ('reported_claim','inferred_relationship','candidate')),
    method TEXT NOT NULL,
    event_time TIMESTAMPTZ,
    valid_from TIMESTAMPTZ,
    valid_to TIMESTAMPTZ,
    supersedes TEXT REFERENCES knowledge_claims(id),
    revision_reason TEXT NOT NULL CHECK(revision_reason IN ('initial','source_correction','analysis_revision')),
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    CHECK(valid_from IS NULL OR valid_to IS NULL OR valid_from<valid_to)
);
CREATE INDEX knowledge_claims_source_time_idx ON knowledge_claims(source_id,recorded_at);
CREATE INDEX knowledge_claims_revision_idx ON knowledge_claims(source_id,external_key,recorded_at);
CREATE TABLE knowledge_claim_mentions (
    claim_id TEXT NOT NULL REFERENCES knowledge_claims(id),
    mention_id TEXT NOT NULL REFERENCES knowledge_mentions(id),
    role TEXT NOT NULL CHECK(role IN ('subject','object')),
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(claim_id,mention_id,role)
);
CREATE TABLE knowledge_support (
    claim_id TEXT NOT NULL REFERENCES knowledge_claims(id),
    evidence_id UUID NOT NULL REFERENCES document_evidence(id),
    stance TEXT NOT NULL CHECK(stance IN ('supports','contradicts')),
    quote TEXT NOT NULL,
    representation TEXT NOT NULL DEFAULT 'normalized_v1',
    independence TEXT NOT NULL CHECK(independence IN ('unknown','reviewed_independent','repetition')),
    lineage_key TEXT,
    origin_evidence_id UUID REFERENCES document_evidence(id),
    review_basis TEXT NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(claim_id,evidence_id,stance)
);
CREATE TABLE knowledge_reviews (
    id TEXT PRIMARY KEY,
    claim_id TEXT NOT NULL REFERENCES knowledge_claims(id),
    state TEXT NOT NULL CHECK(state IN ('unverified','uncertain','disputed','independently_verified')),
    basis TEXT NOT NULL,
    actor TEXT NOT NULL DEFAULT current_user,
    evidence_ids JSONB NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE knowledge_events (
    id TEXT PRIMARY KEY,
    claim_id TEXT NOT NULL REFERENCES knowledge_claims(id),
    reported_key TEXT NOT NULL,
    evidence_id UUID NOT NULL REFERENCES document_evidence(id),
    event_time TIMESTAMPTZ NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE graph_outbox (
    id BIGSERIAL PRIMARY KEY,
    schema_version INTEGER NOT NULL DEFAULT 1 CHECK(schema_version=1),
    kind TEXT NOT NULL CHECK(kind IN ('revision','observation','evidence','claim')),
    object_key TEXT NOT NULL,
    payload JSONB NOT NULL,
    payload_sha256 TEXT NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    UNIQUE(schema_version,kind,object_key,payload_sha256)
);
CREATE TABLE graph_identity (
    singleton BOOLEAN PRIMARY KEY DEFAULT true CHECK(singleton),
    id UUID NOT NULL DEFAULT gen_random_uuid()
);
INSERT INTO graph_identity(singleton) VALUES(true);
CREATE TABLE projection_targets (
    namespace UUID PRIMARY KEY,
    label TEXT NOT NULL,
    owner_key TEXT NOT NULL,
    schema_version INTEGER NOT NULL DEFAULT 1 CHECK(schema_version=1),
    created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    active_token UUID,
    active_ids BIGINT[] NOT NULL DEFAULT '{}',
    lease_until TIMESTAMPTZ,
    available_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    retry_attempt INTEGER NOT NULL DEFAULT 0,
    last_error_code TEXT,
    last_success_at TIMESTAMPTZ,
    checkpoint_id BIGINT NOT NULL DEFAULT 0,
    CHECK((active_token IS NULL)=(lease_until IS NULL))
);
CREATE TABLE projection_receipts (
    namespace UUID NOT NULL REFERENCES projection_targets(namespace),
    outbox_id BIGINT NOT NULL REFERENCES graph_outbox(id),
    projected_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY(namespace,outbox_id)
);
CREATE TABLE projection_objects (
    namespace UUID NOT NULL REFERENCES projection_targets(namespace),
    object_kind TEXT NOT NULL CHECK(object_kind IN ('node','edge')),
    id TEXT NOT NULL,
    payload_sha256 TEXT NOT NULL,
    PRIMARY KEY(namespace,object_kind,id)
);

CREATE FUNCTION oie_revision_snapshot(key UUID) RETURNS JSONB LANGUAGE SQL VOLATILE SET TimeZone='UTC' AS $$
 SELECT jsonb_build_object('source',jsonb_build_object('id',s.id,'registered_at',s.registered_at),
 'revision',jsonb_build_object('id',v.id,'source_id',v.source_id,'recorded_at',v.recorded_at,'known_at',LEAST(v.recorded_at,(SELECT MIN(r.started_at) FROM ingestion_runs r WHERE r.source_revision_id=v.id)),'config_sha256',v.config_sha256,'name',v.config->>'name','category',COALESCE(v.config->>'category','uncategorized')))
 FROM source_revisions v JOIN sources s ON s.id=v.source_id WHERE v.id=key
$$;
CREATE FUNCTION oie_observation_snapshot(key UUID) RETURNS JSONB LANGUAGE SQL VOLATILE SET TimeZone='UTC' AS $$
 SELECT oie_revision_snapshot(r.source_revision_id)||jsonb_build_object('observation',jsonb_build_object('id',f.id,'run_id',f.run_id,'purpose',f.purpose,'requested_at',f.requested_at,'received_at',f.received_at,'status',f.status,'body_sha256',f.body_sha256,'body_complete',f.body_complete,'error_code',f.error_code))
 FROM fetches f JOIN ingestion_runs r ON r.id=f.run_id WHERE f.id=key AND f.error_code IS DISTINCT FROM 'response_unobserved'
$$;
CREATE FUNCTION oie_evidence_snapshot(key UUID) RETURNS JSONB LANGUAGE SQL VOLATILE SET TimeZone='UTC' AS $$
 SELECT oie_observation_snapshot(f.id)||jsonb_build_object('document',jsonb_build_object('id',d.id,'content_sha256',d.content_sha256,'normalization_version',d.normalization_version,'epistemic_status',d.epistemic_status,'first_ingested_at',d.first_ingested_at),
 'evidence',to_jsonb(e),'known_at',r.finished_at)
 FROM document_evidence e JOIN documents d ON d.id=e.document_id JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id WHERE e.id=key AND r.state='succeeded'
$$;
CREATE FUNCTION oie_enqueue_graph(event_kind TEXT,key TEXT,snapshot JSONB) RETURNS VOID LANGUAGE SQL AS $$
 INSERT INTO graph_outbox(kind,object_key,payload,payload_sha256)
 SELECT event_kind,key,snapshot,encode(sha256(convert_to(snapshot::text,'UTF8')),'hex') WHERE snapshot IS NOT NULL
 ON CONFLICT DO NOTHING
$$;
CREATE FUNCTION oie_graph_owner() RETURNS TEXT LANGUAGE SQL STABLE AS $$
 SELECT encode(sha256(convert_to(id::text||':'||current_database()||':'||current_schema(),'UTF8')),'hex') FROM graph_identity WHERE singleton
$$;
CREATE FUNCTION oie_queue_claim(key TEXT,anchors UUID[],review_key TEXT DEFAULT NULL,event_key TEXT DEFAULT NULL) RETURNS VOID LANGUAGE plpgsql SET TimeZone='UTC' AS $$
DECLARE refs UUID[];
BEGIN
 SELECT array_agg(DISTINCT id) INTO refs FROM (
  SELECT unnest(anchors) AS id
  UNION SELECT m.evidence_id FROM knowledge_claims c JOIN knowledge_mentions m ON m.id=c.subject_id WHERE c.id=key
  UNION SELECT jsonb_array_elements_text(r.evidence_ids)::uuid FROM knowledge_reviews r WHERE r.id=review_key
  UNION SELECT e.evidence_id FROM knowledge_events e WHERE e.id=event_key
 ) x;
 PERFORM oie_enqueue_graph('claim',key,jsonb_build_object(
 'claim',(SELECT to_jsonb(c)||jsonb_build_object('primary_evidence_id',m.evidence_id) FROM knowledge_claims c JOIN knowledge_mentions m ON m.id=c.subject_id WHERE c.id=key),
 'mentions',COALESCE((SELECT jsonb_agg(to_jsonb(m)||jsonb_build_object('role',cm.role,'linked_at',cm.recorded_at) ORDER BY m.id,cm.role) FROM knowledge_mentions m JOIN knowledge_claim_mentions cm ON cm.mention_id=m.id WHERE cm.claim_id=key AND m.evidence_id=ANY(refs)),'[]'),
 'entities',COALESCE((SELECT jsonb_agg(to_jsonb(e) ORDER BY e.id) FROM knowledge_entities e WHERE e.id IN(SELECT m.entity_id FROM knowledge_mentions m JOIN knowledge_claim_mentions cm ON cm.mention_id=m.id WHERE cm.claim_id=key AND m.evidence_id=ANY(refs))),'[]'),
 'support',COALESCE((SELECT jsonb_agg(to_jsonb(s)||jsonb_build_object('snapshot',oie_evidence_snapshot(s.evidence_id)) ORDER BY s.evidence_id,s.stance) FROM knowledge_support s WHERE s.claim_id=key AND s.evidence_id=ANY(refs)),'[]'),
 'reviews',COALESCE((SELECT jsonb_agg(to_jsonb(r) ORDER BY r.id) FROM knowledge_reviews r WHERE r.id=review_key),'[]'),
 'events',COALESCE((SELECT jsonb_agg(to_jsonb(e) ORDER BY e.id) FROM knowledge_events e WHERE e.id=event_key),'[]'),
 'previous',(SELECT to_jsonb(p)||jsonb_build_object('primary_evidence_id',m.evidence_id) FROM knowledge_claims c JOIN knowledge_claims p ON p.id=c.supersedes JOIN knowledge_mentions m ON m.id=p.subject_id WHERE c.id=key)
 ));
END
$$;
CREATE FUNCTION oie_graph_revision_trigger() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN PERFORM oie_enqueue_graph('revision',NEW.id::text,oie_revision_snapshot(NEW.id));RETURN NEW;END $$;
CREATE TRIGGER graph_revision AFTER INSERT ON source_revisions FOR EACH ROW EXECUTE FUNCTION oie_graph_revision_trigger();
CREATE FUNCTION oie_graph_observation_trigger() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 IF NEW.error_code IS DISTINCT FROM 'response_unobserved' THEN
  PERFORM oie_enqueue_graph('observation',NEW.id::text,oie_observation_snapshot(NEW.id));
 END IF;RETURN NEW;
END $$;
CREATE TRIGGER graph_observation AFTER INSERT OR UPDATE ON fetches FOR EACH ROW EXECUTE FUNCTION oie_graph_observation_trigger();
CREATE FUNCTION oie_graph_run_trigger() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE key UUID;
BEGIN
 IF NEW.state='succeeded' AND OLD.state='running' THEN
  FOR key IN SELECT e.id FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id WHERE f.run_id=NEW.id ORDER BY e.id LOOP
   PERFORM oie_enqueue_graph('evidence',key::text,oie_evidence_snapshot(key));
  END LOOP;
 END IF;RETURN NEW;
END $$;
CREATE TRIGGER graph_completed_run AFTER UPDATE ON ingestion_runs FOR EACH ROW EXECUTE FUNCTION oie_graph_run_trigger();

-- A migration adds derived metadata only; all historical source/evidence rows stay unchanged.
SELECT oie_enqueue_graph('revision',id::text,oie_revision_snapshot(id)) FROM source_revisions ORDER BY id;
SELECT oie_enqueue_graph('observation',id::text,oie_observation_snapshot(id)) FROM fetches WHERE error_code IS DISTINCT FROM 'response_unobserved' ORDER BY id;
SELECT oie_enqueue_graph('evidence',id::text,oie_evidence_snapshot(id)) FROM document_evidence ORDER BY id;
