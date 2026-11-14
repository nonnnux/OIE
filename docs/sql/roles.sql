-- Review-only template for a dedicated OIE public schema. Not run automatically.
-- No LOGIN, passwords, existing-role changes, DELETE or TRUNCATE grants.
CREATE ROLE oie_reader NOLOGIN;
CREATE ROLE oie_ingestor NOLOGIN;
CREATE ROLE oie_operator NOLOGIN;
GRANT USAGE ON SCHEMA public TO oie_reader, oie_ingestor, oie_operator;
GRANT SELECT ON sources, source_revisions, ingestion_runs, documents, document_evidence TO oie_reader;
GRANT SELECT(id,run_id,purpose,requested_url,requested_at,received_at,status,body_sha256,body_complete,error_code)
    ON fetches TO oie_reader;
GRANT INSERT ON audit_events TO oie_reader;
GRANT SELECT,INSERT,UPDATE ON sources,source_revisions,ingestion_runs,fetches,source_state,origin_budgets TO oie_ingestor;
GRANT SELECT,INSERT ON documents,document_evidence,audit_events TO oie_ingestor;
GRANT SELECT,INSERT ON source_controls TO oie_ingestor;
GRANT SELECT ON ALL TABLES IN SCHEMA public TO oie_operator;
GRANT INSERT,UPDATE ON source_controls,retention_rules TO oie_operator;
GRANT INSERT ON preservation_holds,audit_events TO oie_operator;
-- Phase 2: reader sees metadata/annotations, never raw body; projection is a DB-authorized CLI.
GRANT SELECT ON source_controls,knowledge_entities,knowledge_mentions,knowledge_claims,
    knowledge_claim_mentions,knowledge_support,knowledge_reviews,knowledge_events,
    projection_targets,projection_receipts,projection_objects,graph_outbox,graph_identity TO oie_reader;
GRANT SELECT,INSERT ON graph_outbox TO oie_ingestor;
GRANT USAGE ON SEQUENCE graph_outbox_id_seq TO oie_ingestor;
GRANT SELECT ON graph_identity TO oie_ingestor;
GRANT INSERT ON knowledge_entities,knowledge_mentions,knowledge_claims,knowledge_claim_mentions,
    knowledge_support,knowledge_reviews,knowledge_events,graph_outbox,projection_targets,
    projection_receipts,projection_objects TO oie_operator;
GRANT UPDATE ON projection_targets TO oie_operator;
GRANT USAGE ON SEQUENCE graph_outbox_id_seq TO oie_operator;
-- Phase 2.5: no automatic grant application; semantic history needs SELECT/INSERT only.
GRANT SELECT ON semantic_runs,semantic_objects,semantic_reviews,semantic_resolutions,
    semantic_identity_reviews,semantic_lineage_reviews,semantic_correlations,
    semantic_correlation_reviews,semantic_verifications TO oie_reader;
GRANT SELECT ON semantic_publications,semantic_entity_origins TO oie_reader;
GRANT INSERT ON semantic_runs,semantic_objects,semantic_reviews,semantic_resolutions,
    semantic_identity_reviews,semantic_lineage_reviews,semantic_correlations,
    semantic_correlation_reviews,semantic_verifications TO oie_operator;
GRANT INSERT ON semantic_publications,semantic_entity_origins TO oie_operator;
GRANT UPDATE(confirmed_at) ON semantic_publications TO oie_operator;
-- Backup tools additionally need reviewed pg_dump permissions and
-- EXECUTE on pg_catalog.pg_control_system() for instance-identity verification.
-- Creating an isolated restore DB needs a separate CREATEDB operator credential.
