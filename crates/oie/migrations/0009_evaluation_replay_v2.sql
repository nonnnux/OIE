-- Additive v2 evaluation authority; never rewrites v1, evidence, or graph records.
CREATE TABLE evaluation_datasets_v2 (
 manifest_hash TEXT PRIMARY KEY CHECK(manifest_hash ~ '^[0-9a-f]{64}$'),
 dataset_id TEXT NOT NULL, revision TEXT NOT NULL, schema_version INTEGER NOT NULL CHECK(schema_version=2),
 manifest JSONB NOT NULL, canonical_manifest BYTEA NOT NULL,
 sealed_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 UNIQUE(dataset_id,revision),
 CHECK(convert_from(canonical_manifest,'UTF8')::jsonb=manifest)
);
CREATE TABLE evaluation_dataset_items_v2 (
 manifest_hash TEXT NOT NULL REFERENCES evaluation_datasets_v2(manifest_hash),
 document_id UUID NOT NULL REFERENCES documents(id),
 evidence_id UUID NOT NULL REFERENCES document_evidence(id),
 partition TEXT NOT NULL CHECK(partition IN ('development','calibration','heldout','excluded')),
 selected BOOLEAN NOT NULL, item JSONB NOT NULL,
 PRIMARY KEY(manifest_hash,document_id)
);
CREATE TABLE evaluation_attributions_v2 (
 manifest_hash TEXT NOT NULL, document_id UUID NOT NULL,
 evidence_id UUID NOT NULL REFERENCES document_evidence(id),
 source_id TEXT NOT NULL REFERENCES sources(id), source_revision_id UUID NOT NULL REFERENCES source_revisions(id),
 attribution JSONB NOT NULL,
 PRIMARY KEY(manifest_hash,document_id,evidence_id),
 FOREIGN KEY(manifest_hash,document_id) REFERENCES evaluation_dataset_items_v2(manifest_hash,document_id)
);
CREATE TABLE evaluation_replays_v2 (
 id TEXT PRIMARY KEY, manifest_hash TEXT NOT NULL REFERENCES evaluation_datasets_v2(manifest_hash),
 definition JSONB NOT NULL, canonical_definition BYTEA NOT NULL,
 definition_sha256 TEXT NOT NULL CHECK(definition_sha256 ~ '^[0-9a-f]{64}$'),
 state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','running','completed')),
 fence BIGINT NOT NULL DEFAULT 0 CHECK(fence>=0), current_attempt UUID, lease_until TIMESTAMPTZ,
 created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(), completed_at TIMESTAMPTZ,
 CHECK((state='completed')=(completed_at IS NOT NULL)),
 CHECK((state='running')=(current_attempt IS NOT NULL AND lease_until IS NOT NULL)),
 CHECK(convert_from(canonical_definition,'UTF8')::jsonb=definition),
 CHECK(encode(sha256(canonical_definition),'hex')=definition_sha256)
);
CREATE TABLE evaluation_replay_attempts_v2 (
 id UUID PRIMARY KEY, replay_id TEXT NOT NULL REFERENCES evaluation_replays_v2(id),
 fence BIGINT NOT NULL CHECK(fence>0), owner_identity TEXT NOT NULL DEFAULT oie_graph_owner(), started_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 initial_lease_until TIMESTAMPTZ NOT NULL,
 UNIQUE(replay_id,fence), UNIQUE(id,replay_id,fence)
);
ALTER TABLE evaluation_replays_v2 ADD CONSTRAINT evaluation_replay_current_attempt_v2_fk
 FOREIGN KEY(current_attempt,id,fence) REFERENCES evaluation_replay_attempts_v2(id,replay_id,fence) DEFERRABLE INITIALLY DEFERRED;
CREATE TABLE evaluation_replay_events_v2 (
 id UUID PRIMARY KEY, replay_id TEXT NOT NULL REFERENCES evaluation_replays_v2(id),
 attempt_id UUID NOT NULL, fence BIGINT NOT NULL,
 kind TEXT NOT NULL CHECK(kind IN ('started','expired','renewed','completed','retryable_error','published','identical','conflict')),
 payload JSONB, recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 FOREIGN KEY(attempt_id,replay_id,fence) REFERENCES evaluation_replay_attempts_v2(id,replay_id,fence)
);
CREATE TABLE evaluation_replay_results_v2 (
 replay_id TEXT NOT NULL REFERENCES evaluation_replays_v2(id), document_id UUID NOT NULL REFERENCES documents(id),
 attempt_id UUID NOT NULL, fence BIGINT NOT NULL,
 output_sha256 TEXT NOT NULL CHECK(output_sha256 ~ '^[0-9a-f]{64}$'),
 payload JSONB NOT NULL, canonical_payload BYTEA NOT NULL,
 elapsed_ns BIGINT NOT NULL CHECK(elapsed_ns>=0), recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 PRIMARY KEY(replay_id,document_id),
 FOREIGN KEY(attempt_id,replay_id,fence) REFERENCES evaluation_replay_attempts_v2(id,replay_id,fence),
 CHECK(convert_from(canonical_payload,'UTF8')::jsonb=payload),
 CHECK(output_sha256=payload->>'output_sha256')
);
CREATE INDEX evaluation_replay_events_v2_run_idx ON evaluation_replay_events_v2(replay_id,recorded_at,id);

CREATE FUNCTION evaluation_v2_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN RAISE EXCEPTION 'immutable evaluation v2 record; preserve history'; END $$;
CREATE FUNCTION evaluation_v2_replay_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
 IF TG_OP<>'UPDATE' THEN RAISE EXCEPTION 'replay execution cannot be removed'; END IF;
 IF ROW(NEW.id,NEW.manifest_hash,NEW.definition,NEW.canonical_definition,NEW.definition_sha256,NEW.created_at)
    IS DISTINCT FROM ROW(OLD.id,OLD.manifest_hash,OLD.definition,OLD.canonical_definition,OLD.definition_sha256,OLD.created_at)
    OR OLD.state='completed' THEN RAISE EXCEPTION 'immutable replay definition/completion'; END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER evaluation_replay_guard_v2 BEFORE UPDATE OR DELETE ON evaluation_replays_v2
 FOR EACH ROW EXECUTE FUNCTION evaluation_v2_replay_guard();
CREATE TRIGGER evaluation_replay_truncate_guard_v2 BEFORE TRUNCATE ON evaluation_replays_v2
 FOR EACH STATEMENT EXECUTE FUNCTION evaluation_v2_immutable();
DO $$ DECLARE table_name TEXT; BEGIN
 FOREACH table_name IN ARRAY ARRAY['evaluation_datasets_v2','evaluation_dataset_items_v2','evaluation_attributions_v2','evaluation_replay_attempts_v2','evaluation_replay_events_v2','evaluation_replay_results_v2'] LOOP
  EXECUTE format('CREATE TRIGGER immutable_row_v2 BEFORE UPDATE OR DELETE ON %I FOR EACH ROW EXECUTE FUNCTION evaluation_v2_immutable()',table_name);
  EXECUTE format('CREATE TRIGGER immutable_table_v2 BEFORE TRUNCATE ON %I FOR EACH STATEMENT EXECUTE FUNCTION evaluation_v2_immutable()',table_name);
 END LOOP;
END $$;
CREATE FUNCTION evaluation_v2_item_guard() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE m JSONB; d documents%ROWTYPE; e document_evidence%ROWTYPE;
BEGIN
 SELECT manifest INTO STRICT m FROM evaluation_datasets_v2 WHERE manifest_hash=NEW.manifest_hash;
 SELECT * INTO STRICT d FROM documents WHERE id=NEW.document_id;
 SELECT * INTO STRICT e FROM document_evidence WHERE id=NEW.evidence_id;
 IF e.document_id<>d.id OR NEW.item->'document'->>'document_id'<>d.id::text
    OR NEW.item->'document'->>'title'<>d.title OR NEW.item->'document'->>'body'<>d.body
    OR NEW.item->'document'->>'content_sha256'<>d.content_sha256
    OR NEW.item->>'primary_evidence_id'<>e.id::text OR NEW.item->>'partition'<>NEW.partition
    OR NEW.selected<>(jsonb_array_length(NEW.item->'exclusion_reasons')=0 AND NEW.partition<>'excluded')
    OR NOT EXISTS(SELECT 1 FROM jsonb_array_elements(m->'payload'->'items') x WHERE x=NEW.item)
 THEN RAISE EXCEPTION 'dataset item evidence/manifest mismatch'; END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER evaluation_dataset_item_guard_v2 BEFORE INSERT ON evaluation_dataset_items_v2
 FOR EACH ROW EXECUTE FUNCTION evaluation_v2_item_guard();
CREATE FUNCTION evaluation_v2_attribution_guard() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE item_payload JSONB;
BEGIN
 SELECT item INTO STRICT item_payload FROM evaluation_dataset_items_v2 WHERE manifest_hash=NEW.manifest_hash AND document_id=NEW.document_id;
 IF NOT EXISTS(SELECT 1 FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id JOIN ingestion_runs r ON r.id=f.run_id
    WHERE e.id=NEW.evidence_id AND e.document_id=NEW.document_id AND r.source_id=NEW.source_id AND r.source_revision_id=NEW.source_revision_id
      AND NEW.attribution->>'raw_response_sha256'=f.body_sha256)
    OR NEW.attribution->>'evidence_id'<>NEW.evidence_id::text OR NEW.attribution->>'source_id'<>NEW.source_id
    OR NEW.attribution->>'source_revision_id'<>NEW.source_revision_id::text
    OR NOT EXISTS(SELECT 1 FROM jsonb_array_elements(item_payload->'document'->'attributions') x WHERE x=NEW.attribution)
 THEN RAISE EXCEPTION 'dataset attribution mismatch'; END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER evaluation_attribution_guard_v2 BEFORE INSERT ON evaluation_attributions_v2
 FOR EACH ROW EXECUTE FUNCTION evaluation_v2_attribution_guard();
CREATE FUNCTION evaluation_v2_result_guard() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE r evaluation_replays_v2%ROWTYPE;
BEGIN
 SELECT * INTO STRICT r FROM evaluation_replays_v2 WHERE id=NEW.replay_id FOR UPDATE;
 IF r.state<>'running' OR r.current_attempt<>NEW.attempt_id OR r.fence<>NEW.fence OR r.lease_until<=clock_timestamp()
    OR NEW.payload->>'replay_id'<>NEW.replay_id OR NEW.payload->>'document_id'<>NEW.document_id::text
    OR NOT EXISTS(SELECT 1 FROM evaluation_dataset_items_v2 i WHERE i.manifest_hash=r.manifest_hash AND i.document_id=NEW.document_id AND i.selected AND i.evidence_id::text=NEW.payload->>'evidence_id')
    OR NOT EXISTS(SELECT 1 FROM evaluation_replay_attempts_v2 a WHERE a.id=NEW.attempt_id AND a.owner_identity=oie_graph_owner())
    OR NEW.payload->'outcome'->>'code'='worker_interrupted'
 THEN RAISE EXCEPTION 'stale replay worker or invalid result'; END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER evaluation_result_guard_v2 BEFORE INSERT ON evaluation_replay_results_v2
 FOR EACH ROW EXECUTE FUNCTION evaluation_v2_result_guard();
-- v2 material has no public HTTP route; local operations use existing DB authorization.
REVOKE ALL ON evaluation_datasets_v2,evaluation_dataset_items_v2,evaluation_attributions_v2,evaluation_replays_v2,evaluation_replay_attempts_v2,evaluation_replay_events_v2,evaluation_replay_results_v2 FROM PUBLIC;
