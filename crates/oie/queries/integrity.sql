SELECT jsonb_build_object(
 'orphaned_evidence',(SELECT COUNT(*) FROM document_evidence e LEFT JOIN documents d ON d.id=e.document_id LEFT JOIN fetches f ON f.id=e.fetch_id WHERE d.id IS NULL OR f.id IS NULL),
 'missing_observation_runs',(SELECT COUNT(*) FROM fetches f LEFT JOIN ingestion_runs r ON r.id=f.run_id WHERE r.id IS NULL),
 'missing_document_evidence',(SELECT COUNT(*) FROM documents d WHERE NOT EXISTS(SELECT 1 FROM document_evidence e WHERE e.document_id=d.id)),
 'invalid_run_revision',(SELECT COUNT(*) FROM ingestion_runs r LEFT JOIN source_revisions v ON v.id=r.source_revision_id WHERE v.id IS NULL OR v.source_id<>r.source_id OR v.config<>r.source_snapshot),
 'invalid_current_revision',(SELECT COUNT(*) FROM sources s LEFT JOIN source_revisions v ON v.id=s.revision_id WHERE v.id IS NULL OR v.source_id<>s.id OR v.config<>s.config),
 'revision_hash_mismatch',(SELECT COUNT(*) FROM source_revisions WHERE config_sha256<>encode(sha256(convert_to(config::text,'UTF8')),'hex')),
 'raw_hash_mismatch',(SELECT COUNT(*) FROM fetches WHERE body_sha256<>encode(sha256(body),'hex')),
 'duplicate_document_content',(SELECT COUNT(*) FROM (SELECT title,body FROM documents GROUP BY title,body HAVING COUNT(*)>1) x),
 'missing_required_times',(SELECT COUNT(*) FROM fetches WHERE requested_at IS NULL OR received_at IS NULL)+(SELECT COUNT(*) FROM document_evidence WHERE observed_at IS NULL)+(SELECT COUNT(*) FROM documents WHERE first_ingested_at IS NULL),
 'inconsistent_run_state',(SELECT COUNT(*) FROM ingestion_runs WHERE (state='running')<>(finished_at IS NULL) OR (state='failed' AND error_code IS NULL)),
 'observation_time_mismatch',(SELECT COUNT(*) FROM document_evidence e JOIN fetches f ON f.id=e.fetch_id WHERE e.observed_at<>f.received_at)
);
